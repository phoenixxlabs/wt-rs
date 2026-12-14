//! Win32 window: class registration, window procedure, message loop.

use crate::app::*;
use crate::input::MouseButton;
use crate::pane::*;
use crate::render::*;
use crate::util::wide;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use wt_config::Settings;

type Slot = Rc<RefCell<Option<App>>>;

thread_local! {
    /// Every window of the process with its app, oldest first. They all live on this one thread,
    /// which is what lets a tab (and the consoles behind it) move from one window to another.
    static WINDOWS: RefCell<Vec<(isize, Slot)>> = const { RefCell::new(Vec::new()) };
    static FPS_FRAMES: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
    static HUB: Cell<Option<HWND>> = const { Cell::new(None) };
    /// The window whose message is being handled: `with_app` means that one's app.
    static CURRENT: Cell<isize> = const { Cell::new(0) };
    /// A tab being carried around as a window of its own, between mouse down and mouse up.
    static FLOAT: Cell<Option<Float>> = const { Cell::new(None) };
    pub(crate) static TEST_PEER: Cell<Option<isize>>=const{Cell::new(None)};
    pub static TEST_INVALIDATIONS: Cell<u32> = const {Cell::new(0)};
    pub static TEST_MODE: Cell<bool> = const { Cell::new(false) };
}

/// The first window's app, for the code (the self tests) that knows of one window only.
pub struct FirstApp;
pub static APP: FirstApp = FirstApp;

impl FirstApp {
    pub fn with<R>(&self, f: impl FnOnce(&RefCell<Option<App>>) -> R) -> R {
        let slot = WINDOWS.with(|w| w.borrow().first().map(|x| x.1.clone())).unwrap_or_else(|| Rc::new(RefCell::new(None)));
        f(&slot)
    }
}

fn slot_of(hwnd: HWND) -> Option<Slot> {
    WINDOWS.with(|w| w.borrow().iter().find(|x| x.0 == hwnd.0 as isize).map(|x| x.1.clone()))
}

/// Every window of the process, oldest first.
pub fn windows() -> Vec<HWND> {
    WINDOWS.with(|w| w.borrow().iter().map(|x| HWND(x.0 as *mut std::ffi::c_void)).collect())
}

/// Run `f` on the app of one window. None when there is no such window, or its app is in use
/// further up the stack.
pub fn with_app_of<R>(hwnd: HWND, f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let slot = slot_of(hwnd)?;
    let mut g = slot.try_borrow_mut().ok()?;
    Some(f(g.as_mut()?))
}

/// Makes one window the current one until dropped.
struct Current(isize);

impl Current {
    fn enter(hwnd: HWND) -> Current {
        Current(CURRENT.with(|c| c.replace(hwnd.0 as isize)))
    }
}

impl Drop for Current {
    fn drop(&mut self) {
        CURRENT.with(|c| c.set(self.0));
    }
}

fn current() -> HWND {
    HWND(CURRENT.with(|c| c.get()) as *mut std::ffi::c_void)
}

#[derive(Default, Clone)]
pub struct Cli {
    pub profile: Option<String>,
    pub restore: Option<String>,
    pub forwarded_launch: bool,
    pub dir: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub command: Option<String>,
    /// Started by COM to receive a console handoff (no tab of our own).
    pub embedding: bool,
    /// Test hook: where to dump the handed-off session's screen (window stays hidden).
    pub dump: Option<String>,
}

impl Cli {
    pub fn parse(args: &[String]) -> Cli {
        let mut cli = Cli::default();
        let quoted = |rest: &[String]| {
            rest.iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() }).collect::<Vec<_>>().join(" ")
        };
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "-Embedding" | "/Embedding" | "--embedding" => cli.embedding = true,
                "--restore" | "--restore-here" => {
                    cli.restore = Some(args.get(i + 1).cloned().unwrap_or_default());
                    break;
                }
                "--handoff-dump" => {
                    cli.dump = args.get(i + 1).cloned();
                    if let Some(d) = &cli.dump {
                        crate::handoff::set_log(d);
                    }
                    i += 1;
                }
                "-p" | "--profile" => {
                    cli.profile = args.get(i + 1).cloned();
                    i += 1;
                }
                "-d" | "--startingDirectory" => {
                    cli.dir = args.get(i + 1).cloned();
                    i += 1;
                }
                "--cols" => {
                    cli.cols = args.get(i + 1).and_then(|v| v.parse().ok());
                    i += 1;
                }
                "--rows" => {
                    cli.rows = args.get(i + 1).and_then(|v| v.parse().ok());
                    i += 1;
                }
                "--" => {
                    if i + 1 < args.len() {
                        cli.command = Some(quoted(&args[i + 1..]));
                    }
                    break;
                }
                other if !other.starts_with('-') => {
                    cli.command = Some(quoted(&args[i..]));
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        cli
    }
}

/// What a new window starts with, when that is not a fresh tab at the remembered place.
#[derive(Default)]
pub struct Extra {
    /// A tab from another window, instead of a new one. Still here afterwards if the window
    /// could not be made.
    pub adopt: Option<Detached>,
    /// Outer position and size.
    pub place: Option<(i32, i32, i32, i32)>,
    /// Show it without making it the active window.
    pub quiet: bool,
}

/// A tab on its way between windows. `owner` has the mouse; `win` is the window being carried,
/// which is `owner` itself when a window's only tab is dragged.
#[derive(Clone, Copy)]
struct Float {
    owner: isize,
    win: isize,
    grab: (i32, i32),
    target: Option<isize>,
}

const WM_APP_ACTIVATE: u32 = 0x8000 + 20;
const DROP_PROBE: u32 = WM_APP + 130;
const DROP_CLEAR: u32 = WM_APP + 131;
pub(crate) const DROP_OFFER: u32 = WM_APP + 132;
pub(crate) const DROP_READY: u32 = WM_APP + 133;
fn drop_point(pt: POINT) -> LPARAM {
    LPARAM(((pt.x as u16 as u32) | ((pt.y as u16 as u32) << 16)) as isize)
}
fn drop_slot(hwnd: HWND, lp: LPARAM) -> Option<usize> {
    let (x, y) = to_client(hwnd, POINT { x: lo(lp.0), y: hi(lp.0) });
    with_app_of(hwnd, |a| {
        if a.quit || a.drag_tab.is_some() || !matches!(a.overlay, Overlay::None) || !a.over_tab_strip(x, y) {
            return None;
        }
        Some(a.drop_index(x, y))
    })
    .flatten()
}
fn remote_strip(hwnd: HWND, pt: POINT) -> bool {
    unsafe {
        let mut name = [0u16; 32];
        let n = GetClassNameW(hwnd, &mut name);
        if n <= 0 || !name[..n as usize].iter().copied().eq("WtRsWindow".encode_utf16()) {
            return false;
        }
        if crate::live::peer_pid(hwnd).is_none() {
            return false;
        }
        let mut result = 0;
        let _ = SendMessageTimeoutW(
            hwnd,
            DROP_PROBE,
            WPARAM(TEST_MODE.get() as usize),
            drop_point(pt),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            45,
            Some(&mut result),
        );
        result == 1
    }
}
const TIMER_BLINK: usize = 1;
const TIMER_SAVE: usize = 10;
const TIMER_SETTINGS_CHANGED: usize = 11;
const TIMER_IDLE: usize = 12;
const TIMER_WORK: usize = 13;
const TIMER_INSTALL: usize = 14;
const TIMER_SHELLS: usize = 15;
pub(crate) const SETTINGS_CHANGED: u32 = WM_APP + 140;
pub(crate) const WATCH_FAILED: u32 = WM_APP + 141;
pub(crate) const WORK_DONE: u32 = WM_APP + 142;
pub(crate) const SHELLS_READY: u32 = WM_APP + 143;
const INSTALLED: u32 = WM_APP + 144;
pub(crate) const SESSION_CHANGED: u32 = WM_APP + 145;
pub(crate) fn post_event(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(Some(h(hwnd)), msg, WPARAM(0), LPARAM(0));
    }
}
impl App {
    pub(crate) fn arm_animation(&mut self) {
        if !self.animation_timer && !self.hwnd.0.is_null() {
            self.animation_timer = unsafe { SetTimer(Some(self.hwnd), TIMER_ANIM, 33, None) != 0 };
        }
    }

    pub(crate) fn schedule_save(&self) {
        if !TEST_MODE.get() && !self.recovery.off && !self.hwnd.0.is_null() {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_SAVE, 250, None);
            }
        }
    }
}

const TIMER_AUTOSCROLL: usize = 3;
const TIMER_FRAME: usize = 6;
const TIMER_ANIM: usize = 5;
const TIMER_HANDOFF_POKE: usize = 9;

fn lo(l: isize) -> i32 {
    (l & 0xFFFF) as u16 as i16 as i32
}
fn hi(l: isize) -> i32 {
    ((l >> 16) & 0xFFFF) as u16 as i16 as i32
}

pub fn client_size(hwnd: HWND) -> (f32, f32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32)
}

// ---------------------------------------------------------------------- helpers used by App

pub fn open_url(hwnd: HWND, url: &str) {
    let lower = url.to_ascii_lowercase();
    let ok = ["http://", "https://", "ftp://", "file://", "mailto:"].iter().any(|p| lower.starts_with(p));
    if !ok {
        return;
    }
    let u = wide(url);
    unsafe {
        ShellExecuteW(Some(hwnd), w!("open"), PCWSTR(u.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

pub fn open_settings_file(hwnd: HWND) {
    let path = Settings::settings_path();
    let _ = Settings::load(); // makes sure the file exists
    let p = wide(&path.display().to_string());
    unsafe {
        let r = ShellExecuteW(Some(hwnd), w!("open"), PCWSTR(p.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        if (r.0 as isize) <= 32 {
            let args = wide(&format!("\"{}\"", path.display()));
            ShellExecuteW(Some(hwnd), w!("open"), w!("notepad.exe"), PCWSTR(args.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

/// A place for a new window: the size of `from`, a little down and to the right of it.
fn beside(from: HWND) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        GetWindowPlacement(from, &mut wp).ok()?;
        let mut r = wp.rcNormalPosition;
        if wp.showCmd == SW_SHOWNORMAL.0 as u32 {
            let _ = GetWindowRect(from, &mut r);
        }
        let step = (32.0 * GetDpiForWindow(from) as f32 / 96.0) as i32;
        Some((r.left + step, r.top + step, r.right - r.left, r.bottom - r.top))
    }
}

/// Another window in this process (so tabs can go back and forth between the two).
pub fn spawn_new_window(cwd: Option<String>) {
    let cli = Cli { dir: cwd.filter(|d| std::path::Path::new(d).is_dir()), ..Default::default() };
    let mut extra = Extra { place: beside(current()), quiet: true, ..Default::default() };
    if let Some(h) = open(cli, true, Settings::load(), &mut extra) {
        unsafe {
            let _ = PostMessageW(Some(h), WM_APP_ACTIVATE, WPARAM(0), LPARAM(0));
        }
    }
}

/// A tab taken out of `from` becomes a window of its own.
pub fn open_detached(d: Detached, from: HWND) {
    let mut extra = Extra { adopt: Some(d), place: beside(from), quiet: true };
    match open(Cli::default(), true, Settings::load(), &mut extra) {
        Some(h) => unsafe {
            let _ = PostMessageW(Some(h), WM_APP_ACTIVATE, WPARAM(0), LPARAM(0));
        },
        // No window: the caller's app is in use right now, so the tab goes back a moment later.
        None => ORPHANS.with(|o| {
            if let Some(d) = extra.adopt.take() {
                o.borrow_mut().push((from.0 as isize, d));
                unsafe {
                    let _ = PostMessageW(Some(from), WM_APP_RELAYOUT, WPARAM(1), LPARAM(0));
                }
            }
        }),
    }
}

thread_local! {
    /// Tabs that could not get their new window, waiting to go back where they came from.
    static ORPHANS: RefCell<Vec<(isize, Detached)>> = const { RefCell::new(Vec::new()) };
}

fn take_back_orphans(hwnd: HWND) {
    let mine: Vec<Detached> = ORPHANS.with(|o| {
        let mut o = o.borrow_mut();
        let (mine, rest): (Vec<_>, Vec<_>) = o.drain(..).partition(|x| x.0 == hwnd.0 as isize);
        *o = rest;
        mine.into_iter().map(|x| x.1).collect()
    });
    for d in mine {
        let mut d = Some(d);
        with_app_of(hwnd, |a| a.adopt_tab(d.take().unwrap(), usize::MAX));
        if let Some(d) = d {
            ORPHANS.with(|o| o.borrow_mut().push((hwnd.0 as isize, d)));
        }
    }
}

// ---------------------------------------------------------------------- a tab carried between windows

/// The cursor's blink follows the settings.
pub fn set_blink_timer(hwnd: HWND, ms: u32) {
    unsafe {
        SetTimer(Some(hwnd), TIMER_BLINK, ms.clamp(100, 5000), None);
    }
}

/// How solid the carried window is, as the settings of that window have it: None = fully.
fn carry_alpha(win: HWND, over_strip: bool) -> Option<u8> {
    let pct = with_app_of(win, |a| if over_strip { a.settings.tab_drop_opacity } else { a.settings.tab_drag_opacity })
        .unwrap_or(100)
        .clamp(20, 100);
    (pct < 100).then_some((pct as u32 * 255 / 100) as u8)
}

fn set_alpha(hwnd: HWND, alpha: Option<u8>) {
    // A window with a backdrop already blends with what is behind it; leave that one alone.
    if with_app_of(hwnd, |a| a.is_translucent()).unwrap_or(true) {
        return;
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let layered = WS_EX_LAYERED.0 as isize;
        match alpha {
            Some(a) => {
                if ex & layered == 0 {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | layered);
                }
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), a, LWA_ALPHA);
            }
            None if ex & layered != 0 => {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !layered);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            None => {}
        }
    }
}

fn to_client(hwnd: HWND, pt: POINT) -> (f32, f32) {
    let mut p = pt;
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    (p.x as f32, p.y as f32)
}

/// Stop at the first visible window under the carried tab. Never reach through
/// a covering window to a strip behind it.
fn find_target(pt: POINT, carried: HWND) -> Option<HWND> {
    let ours = windows();
    let under = |h: HWND| -> Option<bool> {
        let mut r = RECT::default();
        unsafe { GetWindowRect(h, &mut r).ok()? };
        if pt.x < r.left || pt.x >= r.right || pt.y < r.top || pt.y >= r.bottom {
            return None;
        }
        let (x, y) = to_client(h, pt);
        Some(with_app_of(h, |a| a.over_tab_strip(x, y)).unwrap_or(false))
    };
    if TEST_MODE.with(|t| t.get()) {
        if let Some(peer) = TEST_PEER.get() {
            return remote_strip(h(peer), pt).then_some(h(peer));
        }
        // test windows are never shown, so there is no front or back to go by
        return ours.into_iter().find(|h| *h != carried && under(*h) == Some(true));
    }
    unsafe {
        let mut next = GetTopWindow(None).ok();
        while let Some(h) = next {
            if h != carried && IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() {
                if let Some(strip) = under(h) {
                    return (if ours.contains(&h) { strip } else { remote_strip(h, pt) }).then_some(h);
                }
            }
            next = GetWindow(h, GW_HWNDNEXT).ok().filter(|n| !n.0.is_null());
        }
    }
    None
}

/// From a window's corner to a comfortable spot on its first tab.
fn tab_grab(hwnd: HWND) -> (i32, i32) {
    unsafe {
        let (mut o, mut r) = (POINT::default(), RECT::default());
        let _ = ClientToScreen(hwnd, &mut o);
        let _ = GetWindowRect(hwnd, &mut r);
        let (tx, ty) = with_app_of(hwnd, |a| {
            let s = a.scale();
            a.tab_layout().tabs.first().map_or((70.0 * s, 18.0 * s), |t| (t.x + (t.w * 0.5).min(70.0 * s), t.y + t.h * 0.5))
        })
        .unwrap_or((70.0, 18.0));
        (o.x - r.left + tx as i32, o.y - r.top + ty as i32)
    }
}

/// Tab `ti` of `src` has been pulled off its strip: from here to mouse up it is a window that
/// follows the pointer. A window's only tab takes the window itself along.
fn begin_float(src: HWND, ti: usize, pt: POINT) {
    let Some((count, fullscreen)) = with_app_of(src, |a| (a.tabs.len(), a.fullscreen)) else { return };
    if fullscreen || FLOAT.with(|f| f.get()).is_some() {
        return;
    }
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(src, &mut r);
        let grab;
        let win = if count <= 1 {
            with_app_of(src, |a| {
                a.drag_tab = None;
                a.pressed = Hit::None;
            });
            if IsZoomed(src).as_bool() {
                let _ = ShowWindow(src, SW_RESTORE);
                grab = tab_grab(src);
                let _ = SetWindowPos(src, None, pt.x - grab.0, pt.y - grab.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            } else {
                grab = (pt.x - r.left, pt.y - r.top);
            }
            src
        } else {
            if IsZoomed(src).as_bool() {
                let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                if GetWindowPlacement(src, &mut wp).is_ok() {
                    r = wp.rcNormalPosition;
                }
            }
            let Some(d) = with_app_of(src, |a| a.take_tab(ti)).flatten() else { return };
            let mut extra = Extra { adopt: Some(d), place: Some((pt.x - 80, pt.y - 20, r.right - r.left, r.bottom - r.top)), quiet: true };
            let Some(new) = open(Cli::default(), true, Settings::load(), &mut extra) else {
                if let Some(d) = extra.adopt.take() {
                    with_app_of(src, |a| a.adopt_tab(d, ti));
                }
                return;
            };
            grab = tab_grab(new);
            let _ = SetWindowPos(new, None, pt.x - grab.0, pt.y - grab.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            new
        };
        set_alpha(win, carry_alpha(win, false));
        FLOAT.with(|f| f.set(Some(Float { owner: src.0 as isize, win: win.0 as isize, grab, target: None })));
    }
}

fn h(v: isize) -> HWND {
    HWND(v as *mut std::ffi::c_void)
}

fn clear_hint(hwnd: HWND) {
    if slot_of(hwnd).is_none() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), DROP_CLEAR, WPARAM(0), LPARAM(0));
        }
        return;
    }
    with_app_of(hwnd, |a| {
        if a.drop_hint.take().is_some() {
            a.invalidate();
        }
    });
}

/// The pointer moved while a tab is being carried.
fn float_move(pt: POINT) {
    let Some(mut f) = FLOAT.with(|f| f.get()) else { return };
    unsafe {
        let _ = SetWindowPos(h(f.win), None, pt.x - f.grab.0, pt.y - f.grab.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    let target = find_target(pt, h(f.win));
    if target.map(|t| t.0 as isize) != f.target {
        if let Some(old) = f.target {
            clear_hint(h(old));
        }
        // over a strip it can land on, the carried window thins out so the strip shows through
        set_alpha(h(f.win), carry_alpha(h(f.win), target.is_some()));
    }
    if let Some(t) = target {
        let (x, y) = to_client(t, pt);
        with_app_of(t, |a| {
            let at = a.drop_index(x, y);
            if a.drop_hint != Some(at) {
                a.drop_hint = Some(at);
                a.invalidate();
            }
        });
    }
    f.target = target.map(|t| t.0 as isize);
    // the carried window may have gone meanwhile (see WM_DESTROY)
    if FLOAT.with(|x| x.get()).is_some() {
        FLOAT.with(|x| x.set(Some(f)));
    }
}

/// The button came up (`drop` set), or the drag was called off. Over another window's strip the
/// tab goes in there and the carried window goes away; anywhere else it stays a window.
fn float_end(pt: Option<POINT>, drop: bool) {
    let Some(f) = FLOAT.with(|f| f.take()) else { return };
    let (owner, win) = (h(f.owner), h(f.win));
    let test = TEST_MODE.with(|t| t.get());
    unsafe {
        if GetCapture() == owner {
            let _ = ReleaseCapture();
        }
        let _ = KillTimer(Some(owner), TIMER_AUTOSCROLL);
        with_app_of(owner, |a| {
            a.mouse_buttons_down &= !1;
            a.pressed = Hit::None;
            a.drag_tab = None;
            a.invalidate();
        });
        set_alpha(win, None);
        if let Some(t) = f.target {
            clear_hint(h(t));
        }
        let target = if drop { pt.and_then(|p| find_target(p, win).map(|t| (t, p))) } else { None };
        match target {
            Some((t, p)) if slot_of(t).is_none() => {
                let accepted = crate::live::offer_drop(win, t, drop_point(p)).is_ok();
                clear_hint(t);
                if accepted {
                    let _ = ShowWindow(win, SW_HIDE);
                    let _ = DestroyWindow(win);
                    if !test {
                        let _ = SetForegroundWindow(t);
                    }
                } else {
                    with_app_of(win, |a| a.toast("Could not move the tab. Your session is still here."));
                }
            }
            Some((t, p)) => {
                let at = with_app_of(t, |a| {
                    let (x, y) = to_client(t, p);
                    a.drop_index(x, y)
                })
                .unwrap_or(usize::MAX);
                let Some(d) = with_app_of(win, |a| a.take_tab(a.active)).flatten() else { return };
                let mut d = Some(d);
                with_app_of(t, |a| a.adopt_tab(d.take().unwrap(), at));
                if let Some(d) = d {
                    // the target could not take it: it stays where it was
                    with_app_of(win, |a| a.adopt_tab(d, 0));
                    return;
                }
                let _ = ShowWindow(win, SW_HIDE);
                let _ = DestroyWindow(win);
                if !test {
                    let _ = SetForegroundWindow(t);
                }
            }
            None if !test => {
                let _ = SetForegroundWindow(win);
                let _ = SetFocus(Some(win));
            }
            None => {}
        }
    }
}

fn floating_from(hwnd: HWND) -> bool {
    FLOAT.with(|f| f.get()).is_some_and(|f| f.owner == hwnd.0 as isize)
}

fn screen_point(hwnd: HWND, lp: LPARAM) -> POINT {
    let mut p = POINT { x: lo(lp.0), y: hi(lp.0) };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
    }
    p
}

// ---------------------------------------------------------------------- one process for every window

const HUB_MAGIC: usize = 0x7774_7273;

#[repr(C)]
struct CopyData {
    kind: usize,
    bytes: u32,
    data: *const std::ffi::c_void,
}

unsafe extern "system" fn hub_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_COPYDATA && lp.0 != 0 {
            let cd = &*(lp.0 as *const CopyData);
            if cd.kind != HUB_MAGIC || cd.data.is_null() {
                return LRESULT(0);
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(cd.data as *const u16, cd.bytes as usize / 2));
            let mut parts = text.split('\0').map(str::to_string);
            let from_dir = parts.next().unwrap_or_default();
            let args: Vec<String> = parts.collect();
            let mut cli = Cli::parse(&args);
            cli.forwarded_launch = args.is_empty();
            if cli.embedding || cli.dump.is_some() {
                return LRESULT(0);
            }
            if let Some(d) = &cli.dir {
                if d != "~" && std::path::Path::new(d).is_relative() && !from_dir.is_empty() {
                    cli.dir = Some(std::path::Path::new(&from_dir).join(d).display().to_string());
                }
            }
            if args.is_empty() {
                if let Some(h) = windows().into_iter().rev().find(|h| crate::tray::is_shown(*h) && !IsWindowVisible(*h).as_bool()) {
                    crate::tray::restore(h);
                    return LRESULT(1);
                }
            }
            if args.first().is_some_and(|a| a == "--restore-here") {
                if let (Some(id), [h]) = (cli.restore.as_deref(), windows().as_slice()) {
                    let _ = with_app_of(*h, |a| a.recover(id));
                    return LRESULT(1);
                }
            }
            let place = windows().last().and_then(|w| beside(*w));
            let mut extra = Extra { place, ..Default::default() };
            return LRESULT(open(cli, true, Settings::load(), &mut extra).is_some() as isize);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn own_process_only() -> bool {
    crate::recovery::disabled() || std::env::var_os("WT_RS_OWN_PROCESS").is_some()
}

/// The listening window's class. A test has one of its own, so that it can never reach (or be
/// reached by) the wt-rs the person is working in.
fn hub_class() -> Vec<u16> {
    if TEST_MODE.with(|t| t.get()) {
        return wide(&format!("WtRsHubTest{}", std::process::id()));
    }
    // Different installations can have different optional profiles and versions.
    // Only forward starts to another window using this executable path.
    use std::hash::{DefaultHasher, Hash, Hasher};
    let Ok(path) = std::env::current_exe() else {
        return wide(&format!("WtRsHubPrivate{}", std::process::id()));
    };
    let mut hash = DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut hash);
    path.as_os_str().to_ascii_lowercase().hash(&mut hash);
    wide(&format!("WtRsHub-{:016x}", hash.finish()))
}

/// The first wt-rs listens for the ones started after it.
pub fn create_hub() {
    if own_process_only() {
        return;
    }
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let name = hub_class();
        let class = PCWSTR(name.as_ptr());
        if FindWindowExW(Some(HWND_MESSAGE), None, class, PCWSTR::null()).is_ok_and(|w| !w.0.is_null()) {
            return;
        }
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(hub_proc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        if let Ok(hub) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        ) {
            HUB.set(Some(hub));
        }
    }
}

/// Hand this start over to a wt-rs that is already running, so that the new window is one of
/// its windows and tabs can be dragged between them. False: there is none (or it did not answer),
/// and this process is to run on its own.
pub fn forward(args: &[String]) -> bool {
    if own_process_only() {
        return false;
    }
    unsafe {
        let name = hub_class();
        let Ok(hub) = FindWindowExW(Some(HWND_MESSAGE), None, PCWSTR(name.as_ptr()), PCWSTR::null()) else { return false };
        if hub.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hub, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let dir = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default();
        let mut text: Vec<u16> = dir.encode_utf16().collect();
        for a in args {
            text.push(0);
            text.extend(a.encode_utf16());
        }
        let cd = CopyData { kind: HUB_MAGIC, bytes: (text.len() * 2) as u32, data: text.as_ptr() as *const std::ffi::c_void };
        let mut answer = 0usize;
        let sent = SendMessageTimeoutW(
            hub,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cd as *const CopyData as isize),
            SMTO_ABORTIFHUNG,
            8000,
            Some(&mut answer),
        );
        sent.0 != 0 && answer == 1
    }
}

pub fn flash_if_inactive(app: &App) {
    if app.focused {
        return;
    }
    let fi = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd: app.hwnd,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: 3,
        dwTimeout: 0,
    };
    unsafe {
        let _ = FlashWindowEx(&fi);
    }
}

pub fn toggle_fullscreen(app: &mut App) {
    unsafe {
        let hwnd = app.hwnd;
        if !app.fullscreen {
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            let _ = GetWindowPlacement(hwnd, &mut wp);
            app.saved_placement = Some(wp);
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            app.saved_style = style;
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            app.fullscreen = true;
            SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP.0 | WS_VISIBLE.0) as isize);
            let r = mi.rcMonitor;
            let _ =
                SetWindowPos(hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOOWNERZORDER);
        } else {
            app.fullscreen = false;
            let style = app.saved_style;
            SetWindowLongPtrW(hwnd, GWL_STYLE, if style != 0 { style } else { (WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0) as isize });
            if let Some(wp) = app.saved_placement {
                let _ = SetWindowPlacement(hwnd, &wp);
            }
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
        }
        // Sizes settle through WM_SIZE; make sure we re-layout either way.
        let _ = PostMessageW(Some(hwnd), WM_APP_RELAYOUT, WPARAM(0), LPARAM(0));
    }
}

// ---------------------------------------------------------------------- painting

impl App {
    pub fn release_target(&mut self) {
        self.renderer.clear_target_caches();
        self.target = None;
        self.rt = None;
    }

    fn ensure_target(&mut self) -> bool {
        if self.target.is_some() {
            return true;
        }
        let (w, h) = client_size(self.hwnd);
        unsafe {
            self.apply_backdrop();
            let mut props = D2D1_RENDER_TARGET_PROPERTIES { dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            // renderGpu=false: rasterise on the CPU. No Direct3D device or driver allocations (tens of MB
            // of private memory), at the price of a slower frame build.
            let software = !self.settings.render_gpu || std::env::var_os("WT_RS_SOFTWARE_RENDER").is_some();
            if software {
                props.r#type = D2D1_RENDER_TARGET_TYPE_SOFTWARE;
            }
            if self.is_translucent() {
                // per-pixel alpha so the DWM backdrop shows through
                props.pixelFormat = windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_PREMULTIPLIED,
                };
            }
            let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U { width: w.max(1.0) as u32, height: h.max(1.0) as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            self.renderer.share_window_factory();
            let Ok(hrt) = self.renderer.d2d.CreateHwndRenderTarget(&props, &hprops) else { return false };
            let Ok(rt) = hrt.cast::<ID2D1RenderTarget>() else { return false };
            let Ok(t) = Target::new(rt) else { return false };
            self.renderer.clear_target_caches();
            self.rt = Some(hrt);
            self.target = Some(t);
        }
        true
    }

    /// Does the window let anything show through (a backdrop or an opacity below 100%)?
    pub fn is_translucent(&self) -> bool {
        self.settings.backdrop_kind().is_some() || self.settings.window_opacity < 100 || self.panes.values().any(|p| p.eff.opacity < 100)
    }

    /// Ask DWM for the Windows 11 system backdrop and extend the glass over the whole client area
    /// when translucent. Harmless on older Windows (the attribute is rejected, we keep the normal frame).
    pub fn apply_backdrop(&self) {
        use windows::Win32::UI::Controls::MARGINS;
        unsafe {
            let translucent = self.is_translucent();
            let kind: i32 = self.settings.backdrop_kind().unwrap_or(1); // DWMSBT_NONE
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWINDOWATTRIBUTE(38), &kind as *const _ as *const std::ffi::c_void, 4);
            let m = if translucent {
                MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 }
            } else {
                MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 }
            };
            let _ = DwmExtendFrameIntoClientArea(self.hwnd, &m);
        }
    }

    pub fn paint(&mut self) {
        self.tick_profiles();
        if !self.ensure_target() {
            return;
        }
        let target = self.target.take().unwrap();
        unsafe {
            let start = std::time::Instant::now();
            target.rt.BeginDraw();
            self.draw_all(&target);
            let present = std::time::Instant::now();
            let r = target.rt.EndDraw(None, None);
            FRAME_TIME.set(((present - start).as_micros(), present.elapsed().as_micros()));
            if let Err(e) = r {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.release_target();
                    return; // drop the target; recreated next paint
                }
            }
        }
        self.target = Some(target);
        if self.settings.show_fps {
            let (n, last, t0) = self.fps.get();
            let el = t0.elapsed().as_secs_f32();
            self.fps.set(if el >= 0.5 { (0, (n as f32 / el).round() as u32, std::time::Instant::now()) } else { (n + 1, last, t0) });
            // Request the next frame only after the queue has had a chance to
            // deliver due timers. An always-dirty HWND starves WM_TIMER.
            if !unsafe { IsIconic(self.hwnd).as_bool() } {
                FPS_FRAMES.with(|q| {
                    let mut q = q.borrow_mut();
                    if !q.contains(&self.hwnd) {
                        q.push(self.hwnd);
                    }
                });
            }
        }
    }

    /// Paint `n` frames back to back; returns (average draw ms, average EndDraw/present ms).
    /// The draw part is pure CPU work (building the frame), the present part waits on the display.
    pub fn bench_frames(&mut self, n: u32) -> Option<(f64, f64)> {
        if !self.ensure_target() {
            return None;
        }
        let target = self.target.take()?;
        let (mut draw, mut present) = (0.0, 0.0);
        for _ in 0..n {
            let t0 = std::time::Instant::now();
            unsafe {
                target.rt.BeginDraw();
                self.draw_all(&target);
            }
            let t1 = std::time::Instant::now();
            unsafe {
                let _ = target.rt.EndDraw(None, None);
            }
            draw += (t1 - t0).as_secs_f64();
            present += t1.elapsed().as_secs_f64();
        }
        self.target = Some(target);
        Some((draw * 1000.0 / n as f64, present * 1000.0 / n as f64))
    }

    fn on_size(&mut self) {
        let (w, h) = client_size(self.hwnd);
        if w < 1.0 || h < 1.0 {
            return;
        }
        self.width = w;
        self.height = h;
        self.fit_profile_menu();
        self.maximized = unsafe { IsZoomed(self.hwnd).as_bool() };
        if let Some(hrt) = &self.rt {
            unsafe {
                let _ = hrt.Resize(&D2D_SIZE_U { width: w as u32, height: h as u32 });
            }
        }
        self.relayout();
    }
}

// ---------------------------------------------------------------------- window procedure

/// The app of the window whose message is being handled.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    with_app_of(current(), f)
}

fn button_hit(app: &mut App, hit_code: u32) -> Hit {
    let h = match hit_code {
        HTMINBUTTON => Hit::Min,
        HTMAXBUTTON => Hit::Max,
        HTCLOSE => Hit::Close,
        _ => Hit::None,
    };
    let _ = app;
    h
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let _current = Current::enter(hwnd);
    unsafe {
        if matches!(
            msg,
            WM_KEYDOWN
                | WM_SYSKEYDOWN
                | WM_CHAR
                | WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_MBUTTONDOWN
                | WM_MOUSEWHEEL
                | WM_MOUSEMOVE
                | WM_APP_WAKE
                | WM_SETFOCUS
                | WM_SIZE
        ) {
            crate::memtrim::touch();
        }
        if matches!(
            msg,
            WM_MOUSEMOVE | 0x02A3 | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_KEYDOWN | WM_RBUTTONUP | DROP_OFFER | WM_APP_WAKE
        ) {
            // Nested loops can receive output while the app is already borrowed.
            if with_app(App::arm_animation).is_none() && msg == WM_APP_WAKE {
                SetTimer(Some(hwnd), TIMER_ANIM, 33, None);
            }
        }
        match msg {
            DROP_PROBE | DROP_OFFER => {
                if msg == DROP_PROBE && wp.0 != TEST_MODE.get() as usize {
                    return LRESULT(0);
                }
                let Some(at) = drop_slot(hwnd, lp) else { return LRESULT(0) };
                if msg == DROP_PROBE {
                    with_app(|a| {
                        if a.drop_hint != Some(at) {
                            a.drop_hint = Some(at);
                            a.invalidate();
                        }
                    });
                    return LRESULT(1);
                }
                LRESULT(crate::live::accept_drop(h(wp.0 as isize), hwnd, at).is_ok() as isize)
            }
            DROP_READY => {
                crate::live::poll_drop(hwnd);
                LRESULT(0)
            }
            DROP_CLEAR => {
                with_app(|a| {
                    if a.drop_hint.take().is_some() {
                        a.invalidate();
                    }
                });
                LRESULT(0)
            }
            WM_NCCALCSIZE if wp.0 != 0 => {
                let p = lp.0 as *mut NCCALCSIZE_PARAMS;
                let orig_top = (*p).rgrc[0].top;
                let r = DefWindowProcW(hwnd, msg, wp, lp);
                if r.0 != 0 {
                    return r;
                }
                (*p).rgrc[0].top = orig_top;
                if IsZoomed(hwnd).as_bool() {
                    let dpi = GetDpiForWindow(hwnd);
                    let f = GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    (*p).rgrc[0].top += f;
                }
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let r = DefWindowProcW(hwnd, msg, wp, lp);
                if r.0 != HTCLIENT as isize {
                    return r;
                }
                let mut pt = POINT { x: lo(lp.0), y: hi(lp.0) };
                let _ = ScreenToClient(hwnd, &mut pt);
                let res = with_app(|app| {
                    let (x, y) = (pt.x as f32, pt.y as f32);
                    if !app.fullscreen && !app.maximized {
                        let dpi = GetDpiForWindow(hwnd);
                        let rb = (GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)) as f32 * 0.6;
                        if y < rb {
                            let corner = rb * 3.0;
                            return if x < corner {
                                HTTOPLEFT
                            } else if x > app.width - corner {
                                HTTOPRIGHT
                            } else {
                                HTTOP
                            };
                        }
                    }
                    if matches!(app.overlay, Overlay::Sessions(_) | Overlay::InlineEdit(_))
                        || app.profile_layout().is_some_and(|(l, _)| l.panel.contains(x, y))
                        || app.overlay_rect().is_some_and(|r| r.contains(x, y))
                        || (matches!(app.overlay, Overlay::Layout { .. }) && app.layout_panel().contains(x, y))
                    {
                        return HTCLIENT;
                    }
                    match app.hit_test(x, y) {
                        Hit::Min => HTMINBUTTON,
                        Hit::Max => HTMAXBUTTON,
                        Hit::Close => HTCLOSE,
                        Hit::Caption => HTCAPTION,
                        _ => HTCLIENT,
                    }
                });
                LRESULT(res.unwrap_or(HTCLIENT) as isize)
            }
            WM_NCMOUSEMOVE => {
                let code = wp.0 as u32;
                with_app(|app| {
                    // Empty strip space is non-client, so no WM_MOUSEMOVE
                    // arrives to retire an open submenu when crossing it.
                    app.close_profiles();
                    let h = button_hit(app, code);
                    if h != app.hover {
                        app.hover = h;
                        app.invalidate();
                    }
                });
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                if matches!(code, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCMOUSELEAVE | 0x02A3 => {
                with_app(|app| {
                    app.dismiss_tab_hint();
                    if app.hover != Hit::None {
                        app.hover = Hit::None;
                        app.invalidate();
                    }
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCLBUTTONDOWN => {
                let code = wp.0 as u32;
                // DefWindowProc would start a window move without ever
                // delivering WM_LBUTTONDOWN to the open context menu.
                if with_app(App::dismiss_menu) == Some(true) && code == HTCAPTION {
                    return LRESULT(0);
                }
                if matches!(code, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) {
                    with_app(|app| {
                        app.pressed = button_hit(app, code);
                        app.invalidate();
                    });
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCLBUTTONUP => {
                let code = wp.0 as u32;
                if matches!(code, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) {
                    let pressed = with_app(|app| {
                        let p = app.pressed;
                        app.pressed = Hit::None;
                        app.invalidate();
                        p
                    });
                    if pressed == Some(button_hit_code(code)) {
                        match code {
                            HTMINBUTTON => {
                                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                            }
                            HTMAXBUTTON => {
                                let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
                            }
                            _ => {
                                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCRBUTTONDOWN | WM_NCRBUTTONUP if wp.0 as u32 == HTCAPTION => {
                let mut pt = POINT { x: lo(lp.0), y: hi(lp.0) };
                let _ = ScreenToClient(hwnd, &mut pt);
                let (x, y) = (pt.x as f32, pt.y as f32);
                if with_app(|app| {
                    if !app.empty_strip_at(x, y) {
                        return false;
                    }
                    if msg == WM_NCRBUTTONUP
                        && matches!(app.overlay, Overlay::None | Overlay::Menu { .. } | Overlay::Find | Overlay::Layout { .. })
                    {
                        app.open_strip_menu(x, y);
                    }
                    true
                })
                .unwrap_or(false)
                {
                    return LRESULT(0);
                }
                if msg == WM_NCRBUTTONDOWN {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
                // System menu on right click of the separate title bar.
                let menu = GetSystemMenu(hwnd, false);
                let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, lo(lp.0), hi(lp.0), None, hwnd, None);
                if cmd.0 != 0 {
                    let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd.0 as usize), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                if with_app(|app| {
                    app.flush_output();
                    app.last_frame = Some(std::time::Instant::now());
                    app.paint();
                    if let Some(since) = app.output_since.take() {
                        OUTPUT_TIME.set(since.elapsed().as_micros());
                    }
                })
                .is_none()
                {
                    // Re-entered while the app is borrowed: try again shortly.
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE | WM_WINDOWPOSCHANGED => {
                if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                    SetTimer(Some(hwnd), TIMER_IDLE, crate::memtrim::IDLE_TRIM_MS as u32 + 50, None);
                }
                if msg == WM_WINDOWPOSCHANGED {
                    let r = DefWindowProcW(hwnd, msg, wp, lp);
                    if with_app(|app| app.on_size_pub()).is_none() {
                        let _ = PostMessageW(Some(hwnd), WM_APP_RELAYOUT, WPARAM(0), LPARAM(0));
                    }
                    return r;
                }
                LRESULT(0)
            }
            WM_APP_RELAYOUT => {
                if wp.0 == 1 {
                    take_back_orphans(hwnd);
                }
                with_app(|app| app.on_size_pub());
                LRESULT(0)
            }
            crate::update::READY => {
                crate::update::finish(hwnd);
                LRESULT(0)
            }
            WM_APP_ACTIVATE => {
                if !TEST_MODE.with(|t| t.get()) {
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(Some(hwnd));
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                with_app(|a| {
                    a.end_rail_drag(false);
                    if a.drag_divider.take().is_some() {
                        a.relayout();
                    }
                });
                if floating_from(hwnd) && lp.0 != hwnd.0 as isize {
                    float_end(None, false);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE => {
                with_app(|a| {
                    a.sizing_window = msg == WM_ENTERSIZEMOVE;
                    if !a.sizing_window {
                        a.on_size_pub();
                    }
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SIZING => {
                // Snap to whole terminal cells (single-pane tabs only: with splits there is no one grid).
                let rc = lp.0 as *mut RECT;
                let edge = wp.0 as u32;
                let snapped = with_app(|a| {
                    if !a.settings.snap_to_grid_on_resize || a.fullscreen || a.maximized || a.rects.len() != 1 {
                        return None;
                    }
                    let p = a.focus_pane()?;
                    let pad = a.pane_pad(p);
                    let m = &a.renderer.metrics;
                    let (mut wr, mut cr) = (RECT::default(), RECT::default());
                    GetWindowRect(hwnd, &mut wr).ok()?;
                    GetClientRect(hwnd, &mut cr).ok()?;
                    let nc = ((wr.right - wr.left - cr.right) as f32, (wr.bottom - wr.top - cr.bottom) as f32);
                    Some(crate::geom::snap_size(
                        (((*rc).right - (*rc).left) as f32, ((*rc).bottom - (*rc).top) as f32),
                        nc,
                        (a.width - a.content_rect().w + 2.0 * pad, a.height - a.content_rect().h + 2.0 * pad),
                        (m.cell_w, m.cell_h),
                    ))
                })
                .flatten();
                if let Some((w, h)) = snapped {
                    let (w, h) = (w.round() as i32, h.round() as i32);
                    // keep the edge the user is not dragging fixed
                    if matches!(edge, 1 | 4 | 7) {
                        (*rc).left = (*rc).right - w
                    } else {
                        (*rc).right = (*rc).left + w
                    }
                    if matches!(edge, 3..=5) {
                        (*rc).top = (*rc).bottom - h
                    } else {
                        (*rc).bottom = (*rc).top + h
                    }
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_GETMINMAXINFO => {
                let mmi = lp.0 as *mut MINMAXINFO;
                let dpi = GetDpiForWindow(hwnd) as f32 / 96.0;
                (*mmi).ptMinTrackSize.x = (360.0 * dpi) as i32;
                (*mmi).ptMinTrackSize.y = (220.0 * dpi) as i32;
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                // Windows announces edited environment variables this way; only then is the cached copy
                // for new tabs read again.
                if lp.0 != 0 {
                    let p = lp.0 as *const u16;
                    let mut n = 0;
                    while n < 32 && *p.add(n) != 0 {
                        n += 1;
                    }
                    if String::from_utf16_lossy(std::slice::from_raw_parts(p, n)) == "Environment" {
                        wt_conpty::invalidate_environment();
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_DPICHANGED => {
                let new_dpi = (wp.0 & 0xFFFF) as f32;
                let r = lp.0 as *const RECT;
                let rc = *r;
                with_app(|app| {
                    app.dpi = new_dpi;
                    let spec = font_spec(&app.settings, app.zoom_pt);
                    let _ = app.renderer.set_dpi(new_dpi, &spec);
                });
                let _ = SetWindowPos(hwnd, None, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_NOZORDER | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_APP_WAKE => {
                // Schedule one frame per visible burst. A second notification
                // must never reset the deadline while waiting for that frame.
                with_app(|app| {
                    if app.visible_output() && app.output_since.is_none() && !IsIconic(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() {
                        app.output_since = Some(std::time::Instant::now());
                        let wait = app.last_frame.map_or(0, |t| 12u128.saturating_sub(t.elapsed().as_millis())) as u32;
                        if wait == 0 || SetTimer(Some(hwnd), TIMER_FRAME, wait, None) == 0 {
                            app.invalidate();
                        }
                    }
                });
                LRESULT(0)
            }
            crate::handoff::WM_APP_HANDOFF => {
                let adopted = with_app(|app| app.adopt_handoffs()).unwrap_or(0);
                if adopted > 0 && with_app(|a| a.handoff_dump.is_none()).unwrap_or(true) {
                    if crate::tray::is_shown(hwnd) {
                        crate::tray::restore(hwnd);
                    }
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                    with_app(|a| flash_if_inactive(a));
                }
                LRESULT(0)
            }
            WM_APP_PANE_EXIT => {
                let (id, code) = (wp.0 as u32, lp.0 as u32);
                if with_app(|app| app.panes.contains_key(&id)) == Some(false) {
                    // its tab moved to another window while this was on its way
                    if let Some(other) = windows().into_iter().find(|w| with_app_of(*w, |a| a.panes.contains_key(&id)) == Some(true)) {
                        let _ = PostMessageW(Some(other), msg, wp, lp);
                    }
                    return LRESULT(0);
                }
                with_app(|app| app.on_pane_exit(id, code));
                LRESULT(0)
            }
            SETTINGS_CHANGED | WORK_DONE | SHELLS_READY | INSTALLED => {
                let (id, delay) = match msg {
                    SETTINGS_CHANGED => (TIMER_SETTINGS_CHANGED, 100),
                    INSTALLED => (TIMER_INSTALL, 10),
                    SHELLS_READY => (TIMER_SHELLS, 10),
                    _ => (TIMER_WORK, 10),
                };
                SetTimer(Some(hwnd), id, delay, None);
                LRESULT(0)
            }
            SESSION_CHANGED => {
                with_app(|a| a.schedule_save());
                LRESULT(0)
            }
            WATCH_FAILED => {
                with_app(|a| a.toast("Settings watcher stopped. Use Reload settings for external edits."));
                LRESULT(0)
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_FRAME => {
                        let _ = KillTimer(Some(hwnd), TIMER_FRAME);
                        with_app(|app| {
                            if app.output_since.is_some() {
                                app.invalidate();
                            }
                        });
                    }
                    TIMER_HANDOFF_POKE => {
                        let _ = KillTimer(Some(hwnd), TIMER_HANDOFF_POKE);
                        // test hook: type into the handed-off console and resize it
                        with_app(|a| {
                            let ids: Vec<_> = a.panes.keys().copied().collect();
                            for id in ids {
                                if let Some(p) = a.panes.get_mut(&id) {
                                    p.write(b"hello\r");
                                    p.resize(25, 90);
                                }
                            }
                        });
                    }
                    TIMER_BLINK => {
                        with_app(|app| {
                            // After a long quiet spell the cursor holds still: no repaints, so memory can stay released.
                            let quiet = app.settings.trim_idle_memory && crate::memtrim::idle_ms() >= crate::memtrim::IDLE_BLINK_MS;
                            if app.focused && !quiet {
                                app.blink_on = !app.blink_on;
                                app.invalidate();
                            } else if quiet && !app.blink_on {
                                app.blink_on = true;
                                app.invalidate();
                            }
                        });
                    }
                    TIMER_SETTINGS_CHANGED | TIMER_SAVE | TIMER_WORK | TIMER_INSTALL | TIMER_SHELLS => {
                        let _ = KillTimer(Some(hwnd), wp.0);
                        let result = with_app(|a| {
                            let flags = match wp.0 {
                                TIMER_SETTINGS_CHANGED => crate::recovery::SETTINGS,
                                TIMER_SAVE => crate::recovery::SAVE,
                                TIMER_INSTALL => crate::recovery::VERSION,
                                TIMER_SHELLS => {
                                    a.poll_shells();
                                    return None;
                                }
                                _ => 0,
                            };
                            a.maintenance(flags)
                        });
                        match result {
                            None => {
                                SetTimer(Some(hwnd), wp.0, 50, None);
                            }
                            Some(Some(version)) => {
                                crate::live::poll(version);
                            }
                            _ => {}
                        }
                    }
                    TIMER_IDLE => {
                        let _ = KillTimer(Some(hwnd), TIMER_IDLE);
                        with_app(|app| {
                            if app.settings.trim_idle_memory
                                && !app.settings.show_fps
                                && app.target.is_some()
                                && (IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool())
                                && std::env::var_os("WT_RS_NO_TRIM").is_none()
                            {
                                let remaining = crate::memtrim::IDLE_TRIM_MS.saturating_sub(crate::memtrim::idle_ms());
                                if remaining != 0 {
                                    SetTimer(Some(hwnd), TIMER_IDLE, remaining as u32 + 50, None);
                                    return;
                                }
                                app.release_target();
                                app.renderer.release_idle_layouts();
                                // The D2D factory can retain the D3D device after the last
                                // target is released. Retire it only for dormant windows.
                                if let Ok(factory) = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
                                    app.renderer.d2d = Rc::new(factory);
                                }
                            }
                        });
                    }
                    TIMER_AUTOSCROLL => {
                        with_app(|app| {
                            if app.mouse_buttons_down & 1 != 0 {
                                app.autoscroll_tick();
                            }
                        });
                    }
                    TIMER_ANIM => {
                        crate::live::poll_drop(hwnd);
                        with_app(|app| {
                            app.animation_timer = true;
                            // Hidden windows may never receive WM_PAINT.
                            let output = app.flush_output();
                            app.tick_fold(std::time::Instant::now());
                            app.tick_tab_hint();
                            app.tick_profiles();
                            let animating = app.tick_layout()
                                || app.toast.is_some()
                                || app
                                    .rects
                                    .iter()
                                    .any(|(id, _)| app.panes.get(id).is_some_and(|p| p.term.try_lock().map_or(true, |t| t.animating())))
                                || app.panes.values().any(|p| p.last_progress.0 == wt_term::ProgressState::Indeterminate);
                            let pending = app.pending_fold.is_some()
                                || matches!(app.tab_hint, Some((_, _, false)))
                                || matches!(&app.overlay, Overlay::Sessions(p) if p.pending_visit.is_some())
                                || matches!(&app.overlay, Overlay::Menu { profiles:Some(p), .. } if p.leave.is_some())
                                || crate::live::pending(hwnd);
                            if !animating && !pending && !output {
                                let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                                app.animation_timer = false;
                            }
                            if app.expire_toast() || animating || output {
                                app.invalidate();
                            }
                        });
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_SETFOCUS => {
                with_app(|app| app.on_focus(true));
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                with_app(|app| app.on_focus(false));
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    let kind = with_app(|app| app.cursor_kind).unwrap_or(0);
                    let id = match kind {
                        1 => IDC_IBEAM,
                        2 => IDC_HAND,
                        3 => IDC_SIZEWE,
                        4 => IDC_SIZENS,
                        _ => IDC_ARROW,
                    };
                    if let Ok(c) = LoadCursorW(None, id) {
                        SetCursor(Some(c));
                    }
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SYSCOMMAND => {
                if (wp.0 & 0xFFF0) as u32 == SC_KEYMENU && lp.0 != 0x20 {
                    return LRESULT(0); // pressing Alt must not open the system menu
                }
                if (wp.0 & 0xFFF0) as u32 == SC_MINIMIZE && with_app(|a| a.settings.minimize_to_tray).unwrap_or(false) {
                    crate::tray::minimize(hwnd);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wp.0 as u16;
                if floating_from(hwnd) {
                    if vk == VK_ESCAPE.0 {
                        float_end(None, false);
                    }
                    return LRESULT(0);
                }
                let handled = with_app(|app| app.on_key_down(vk)).unwrap_or(false);
                if msg == WM_SYSKEYDOWN {
                    let alt_space = vk == VK_SPACE.0;
                    if vk == VK_F4.0 || alt_space {
                        return DefWindowProcW(hwnd, msg, wp, lp);
                    }
                    return LRESULT(0);
                }
                if handled {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_KEYUP | WM_SYSKEYUP => {
                with_app(|app| app.on_key_up(wp.0 as u16));
                if msg == WM_SYSKEYUP {
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CHAR => {
                with_app(|app| app.on_char(wp.0 as u16, false));
                LRESULT(0)
            }
            WM_SYSCHAR => {
                with_app(|app| app.on_char(wp.0 as u16, true));
                LRESULT(0)
            }
            WM_DEADCHAR | WM_SYSDEADCHAR => LRESULT(0),
            WM_MOUSEMOVE => {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                if floating_from(hwnd) {
                    float_move(screen_point(hwnd, lp));
                    return LRESULT(0);
                }
                with_app(|app| app.on_mouse_move(lo(lp.0) as f32, hi(lp.0) as f32));
                if let Some(ti) = with_app(|app| app.tear_request.take()).flatten() {
                    let pt = screen_point(hwnd, lp);
                    begin_float(hwnd, ti, pt);
                    float_move(pt);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => {
                let btn = match msg {
                    WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => MouseButton::Left,
                    WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => MouseButton::Right,
                    _ => MouseButton::Middle,
                };
                SetCapture(hwnd);
                let _ = SetFocus(Some(hwnd));
                with_app(|app| {
                    let (x, y) = (lo(lp.0) as f32, hi(lp.0) as f32);
                    if msg == WM_LBUTTONDBLCLK && matches!(app.overlay, Overlay::None) && app.hit_test(x, y) == Hit::RailGrip {
                        app.set_setting(None, "sidebarWidth", "212");
                        app.layout_click = Some(btn);
                    } else if msg != WM_LBUTTONDBLCLK || !app.double_click_name(x, y) {
                        app.on_mouse_down(btn, x, y);
                    }
                });
                if btn == MouseButton::Left {
                    SetTimer(Some(hwnd), TIMER_AUTOSCROLL, 60, None);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                let btn = match msg {
                    WM_LBUTTONUP => MouseButton::Left,
                    WM_RBUTTONUP => MouseButton::Right,
                    _ => MouseButton::Middle,
                };
                if floating_from(hwnd) {
                    if btn == MouseButton::Left {
                        float_end(Some(screen_point(hwnd, lp)), true);
                    }
                    return LRESULT(0);
                }
                with_app(|app| {
                    app.on_mouse_up(btn, lo(lp.0) as f32, hi(lp.0) as f32);
                    if app.mouse_buttons_down == 0 {
                        let _ = ReleaseCapture();
                    }
                });
                if btn == MouseButton::Left {
                    let _ = KillTimer(Some(hwnd), TIMER_AUTOSCROLL);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = hi(wp.0 as isize);
                let mut pt = POINT { x: lo(lp.0), y: hi(lp.0) };
                let _ = ScreenToClient(hwnd, &mut pt);
                with_app(|app| app.on_wheel(delta, pt.x as f32, pt.y as f32));
                LRESULT(0)
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wp.0 as *mut std::ffi::c_void);
                let n = DragQueryFileW(hdrop, u32::MAX, None);
                let mut paths = Vec::new();
                for i in 0..n {
                    let len = DragQueryFileW(hdrop, i, None) as usize;
                    let mut buf = vec![0u16; len + 1];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    paths.push(String::from_utf16_lossy(&buf[..len]));
                }
                DragFinish(hdrop);
                with_app(|app| app.on_drop_paths(paths));
                LRESULT(0)
            }
            WM_CLOSE => {
                if crate::live::pending(hwnd) {
                    return LRESULT(0);
                }
                let confirmed = lp.0 == 1;
                let proceed = with_app(|app| {
                    // Ordinary close and automatic startup must agree about recovery.
                    // Closing a tab or split explicitly still has its own confirmation.
                    if !confirmed && !app.resumes_on_launch() && app.settings.confirm_close_all_tabs {
                        let running = app.panes.values().filter(|p| p.exited.is_none()).count();
                        if running > 1 {
                            app.overlay = Overlay::Confirm {
                                message: format!("Close the window and its {running} running panes?"),
                                yes: Cmd::CloseWindowNow,
                            };
                            app.invalidate();
                            return false;
                        }
                    }
                    if !TEST_MODE.get() && !app.checkpoint(true) && !confirmed {
                        app.overlay = Overlay::Confirm {
                            message: "Could not save this layout. Close anyway and end the running shells?".into(),
                            yes: Cmd::CloseWindowNow,
                        };
                        app.invalidate();
                        return false;
                    }
                    true
                });
                // Never destroy a window whose state is borrowed by a nested message loop.
                if proceed == Some(true) {
                    save_window_state(hwnd);
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            crate::tray::WM_APP_TRAY => {
                match (lp.0 & 0xFFFF) as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => crate::tray::restore(hwnd),
                    WM_RBUTTONUP if crate::tray::context_menu(hwnd) => {
                        crate::tray::remove(hwnd);
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                crate::tray::remove(hwnd);
                if let Some(f) = FLOAT.with(|f| f.get()) {
                    let me = hwnd.0 as isize;
                    if f.owner == me || f.win == me {
                        FLOAT.with(|f| f.set(None));
                        if GetCapture() == h(f.owner) {
                            let _ = ReleaseCapture();
                        }
                        if f.win != me {
                            set_alpha(h(f.win), None);
                        }
                        if let Some(t) = f.target {
                            clear_hint(h(t));
                        }
                    } else if f.target == Some(me) {
                        FLOAT.with(|x| x.set(Some(Float { target: None, ..f })));
                    }
                }
                crate::update::cancel(hwnd);
                // Drop the app first so every pseudoconsole is closed before we quit.
                let slot = WINDOWS.with(|w| {
                    let mut w = w.borrow_mut();
                    w.iter().position(|x| x.0 == hwnd.0 as isize).map(|i| w.remove(i).1)
                });
                if let Some(slot) = slot {
                    let taken = slot.try_borrow_mut().ok().and_then(|mut g| g.take());
                    drop(taken);
                }
                match windows().first() {
                    Some(next) => crate::handoff::retarget_window(hwnd, *next),
                    None => PostQuitMessage(0),
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn button_hit_code(code: u32) -> Hit {
    match code {
        HTMINBUTTON => Hit::Min,
        HTMAXBUTTON => Hit::Max,
        HTCLOSE => Hit::Close,
        _ => Hit::None,
    }
}

impl App {
    pub fn on_size_pub(&mut self) {
        self.on_size();
    }
}

// ---------------------------------------------------------------------- window state

fn state_path() -> std::path::PathBuf {
    Settings::config_dir().join("window.json")
}

fn save_window_state(hwnd: HWND) {
    if TEST_MODE.with(|t| t.get()) {
        return; // tests must never clobber the user's remembered placement
    }
    unsafe {
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if GetWindowPlacement(hwnd, &mut wp).is_ok() {
            let r = wp.rcNormalPosition;
            let maximized = wp.showCmd == SW_SHOWMAXIMIZED.0 as u32;
            let v = serde_json::json!({ "x": r.left, "y": r.top, "w": r.right - r.left, "h": r.bottom - r.top, "max": maximized });
            let _ = std::fs::create_dir_all(Settings::config_dir());
            let _ = std::fs::write(state_path(), v.to_string());
        }
    }
}

fn load_window_state() -> Option<(i32, i32, i32, i32, bool)> {
    let t = std::fs::read_to_string(state_path()).ok()?;
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    let g = |k: &str| v.get(k).and_then(|x| x.as_i64()).map(|x| x as i32);
    let (x, y, w, h) = (g("x")?, g("y")?, g("w")?, g("h")?);
    // Only restore if the window would be visible on some monitor.
    unsafe {
        let pt = POINT { x: x + 80, y: y + 20 };
        if MonitorFromPoint(pt, MONITOR_DEFAULTTONULL).is_invalid() {
            return None;
        }
    }
    if w < 300 || h < 200 {
        return None;
    }
    Some((x, y, w, h, v.get("max").and_then(|m| m.as_bool()).unwrap_or(false)))
}

// ---------------------------------------------------------------------- startup

pub fn create_window() -> Result<HWND, String> {
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = w!("WtRsWindow");
        // The artwork is embedded as resource 1 (see build.rs); fall back to the stock icon.
        let load = |cx: i32, cy: i32| {
            LoadImageW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance::<u16>(1)), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR)
                .ok()
                .map(|h| HICON(h.0))
        };
        let icon = load(GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON))
            .unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
        let icon_small = load(GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)).unwrap_or(icon);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon,
            hIconSm: icon_small,
            lpszClassName: class,
            ..Default::default()
        };
        static REGISTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !REGISTERED.load(std::sync::atomic::Ordering::Relaxed) {
            if RegisterClassExW(&wc) == 0 {
                return Err("RegisterClassExW failed".into());
            }
            REGISTERED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("wt-rs"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1100,
            700,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        Ok(hwnd)
    }
}

pub fn dwm_setup(hwnd: HWND) {
    unsafe {
        // Keep the DWM shadow/rounded corners with our custom frame.
        let m = windows::Win32::UI::Controls::MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const std::ffi::c_void, 4);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
    }
}

pub fn run(cli: Cli) -> i32 {
    crate::live::watch();
    if cli.embedding {
        return run_embedded(cli);
    }
    let hub = cli.dump.is_none();
    let Some(hwnd) = init(cli, true, Settings::load()) else { return 1 };
    if hub {
        create_hub();
    }
    crate::handoff::set_target_window(hwnd);
    crate::handoff::register();
    crate::defterm::heal();
    message_loop()
}

/// Started by Windows to receive a console: no window until the handoff arrives; leave if none does.
fn run_embedded(cli: Cli) -> i32 {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        crate::handoff::set_target_thread(windows::Win32::System::Threading::GetCurrentThreadId());
        if !crate::handoff::register() {
            return 1;
        }
        let timer = SetTimer(None, 0, 20_000, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == crate::handoff::WM_APP_HANDOFF {
                let _ = KillTimer(None, timer);
                let show = cli.dump.is_none();
                let Some(hwnd) = init(cli.clone(), show, Settings::load()) else { return 1 };
                crate::handoff::set_target_window(hwnd);
                crate::defterm::heal();
                return message_loop();
            }
            if msg.message == WM_TIMER && msg.hwnd.0.is_null() {
                return 0;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        msg.wParam.0 as i32
    }
}

// WM_PAINT has priority over WM_TIMER. Give due timers a turn even
// under continuous output, then schedule any FPS benchmark frames.
pub(crate) fn after_paint() {
    unsafe {
        let mut msg = MSG::default();
        if PeekMessageW(&mut msg, None, WM_TIMER, WM_TIMER, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                PostQuitMessage(msg.wParam.0 as i32);
                return;
            }
            DispatchMessageW(&msg);
        }
        for hwnd in FPS_FRAMES.take() {
            if slot_of(hwnd).is_some() {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }
}

// A one-shot local trace for intermittent UI stalls. The writer runs
// off-thread and receives only timing counters, never message payloads.
fn thread_cpu_us() -> u128 {
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    let ticks = |t: FILETIME| ((t.dwHighDateTime as u128) << 32) | t.dwLowDateTime as u128;
    unsafe {
        if GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user).is_err() {
            return 0;
        }
    }
    (ticks(kernel) + ticks(user)) / 10
}

type TimingBatch = ([u128; 9], u32, Vec<(u128, u128)>);
fn timing_trace() -> Option<std::sync::mpsc::SyncSender<TimingBatch>> {
    if !crate::live::installed() {
        return None;
    }
    let dir = Settings::config_dir();
    std::fs::remove_file(dir.join("timing.request")).ok()?;
    let (tx, rx) = std::sync::mpsc::sync_channel::<TimingBatch>(4);
    std::thread::Builder::new()
        .spawn(move || {
            use std::io::Write;
            let Ok(mut log) = std::fs::File::create(dir.join("timing.csv")) else { return };
            let _ = writeln!(log, "unix_s,frames,paint_us,draw_us,present_us,timer_us,wake_us,other_us,slowest_paint_cpu_us,slowest_paint_chrome_us,slowest_paint_panes_us");
            let Ok(file) = std::fs::File::create(dir.join("frames.csv")) else { return };
            let mut frames = std::io::BufWriter::new(file);
            let _ = writeln!(frames, "paint_us,visible_wake_to_paint_end_us");
            // Keep one day of bounded five-second summaries. Limit the
            // detailed trace to the original ten minutes.
            for (max, count, samples) in rx.into_iter().take(17280) {
                for (paint, output) in samples {
                    let _ = writeln!(frames, "{paint},{output}");
                }
                let _ = frames.flush();
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
                let [a, b, c, d, e, f, cpu, chrome, panes] = max;
                let _ = writeln!(log, "{now},{count},{a},{b},{c},{d},{e},{f},{cpu},{chrome},{panes}");
            }
        })
        .ok()?;
    Some(tx)
}

thread_local! {
    pub(crate) static DRAW_STAGES: Cell<(u128,u128)> = const { Cell::new((0,0)) };
    static OUTPUT_TIME: Cell<u128> = const { Cell::new(0) };
    static FRAME_TIME: Cell<(u128,u128)> = const { Cell::new((0,0)) };
}

pub fn message_loop() -> i32 {
    let mut trace = timing_trace();
    let mut since = std::time::Instant::now();
    let mut max = [0; 9];
    let trace_started = since;
    let mut count = 0;
    let mut samples = Vec::new();
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            if msg.message == WM_PAINT {
                OUTPUT_TIME.set(0);
            }
            let cpu = if msg.message == WM_PAINT && trace.is_some() { thread_cpu_us() } else { 0 };
            let start = trace.as_ref().map(|_| std::time::Instant::now());
            DispatchMessageW(&msg);
            if matches!(msg.message, WM_LBUTTONUP | WM_RBUTTONUP | WM_KEYUP | WM_COMMAND | DROP_READY | WM_SETFOCUS | WM_CLOSE) {
                crate::live::retry_deferred();
            }
            if let (Some(start), Some(tx)) = (start, &trace) {
                let elapsed = start.elapsed().as_micros();
                let i = match msg.message {
                    WM_PAINT => {
                        count += 1;
                        if trace_started.elapsed().as_secs() < 600 {
                            samples.push((elapsed, OUTPUT_TIME.take()));
                        }
                        let (chrome, panes) = DRAW_STAGES.take();
                        if elapsed > max[0] {
                            max[6] = thread_cpu_us().saturating_sub(cpu);
                            max[7] = chrome;
                            max[8] = panes;
                        }
                        let (draw, present) = FRAME_TIME.take();
                        max[1] = max[1].max(draw);
                        max[2] = max[2].max(present);
                        0
                    }
                    WM_TIMER => 3,
                    WM_APP_WAKE => 4,
                    _ => 5,
                };
                max[i] = max[i].max(elapsed);
                if since.elapsed().as_secs() >= 5 {
                    if tx.try_send((max, count, std::mem::take(&mut samples))).is_err() {
                        trace = None;
                    }
                    since = std::time::Instant::now();
                    count = 0;
                    max = [0; 9];
                }
            }
            if msg.message == WM_PAINT {
                after_paint();
            }
        }
    }
    // A broker no longer pumps messages and cannot accept new launches.
    if let Some(hub) = HUB.take() {
        unsafe {
            let _ = DestroyWindow(hub);
        }
    }
    crate::live::serve();
    crate::live::finish_drops();
    msg.wParam.0 as i32
}

/// Create the window + app. When `show` is false the window is never made visible.
pub fn init(cli: Cli, show: bool, loaded: (Settings, Vec<String>)) -> Option<HWND> {
    open(cli, show, loaded, &mut Extra::default())
}

/// Create a window and its app: the first one, or one more beside those there are.
pub fn open(cli: Cli, show: bool, loaded: (Settings, Vec<String>), extra: &mut Extra) -> Option<HWND> {
    open_inner(cli, show, loaded, extra, false)
}
pub fn open_inner(cli: Cli, show: bool, loaded: (Settings, Vec<String>), extra: &mut Extra, resuming: bool) -> Option<HWND> {
    // a test's windows stay unseen whoever asks for them
    let show = show && (!TEST_MODE.with(|t| t.get()) || WINDOWS.with(|w| w.borrow().is_empty()));
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let (settings, warnings) = loaded;
    let hwnd = match create_window() {
        Ok(h) => h,
        Err(e) => {
            msgbox(&format!("Could not create the window: {e}"));
            return None;
        }
    };
    let _current = Current::enter(hwnd);
    let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
    let notify = Notify::new();
    notify.hwnd.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
    let initial_cols = cli.cols.unwrap_or(settings.initial_cols) as f32;
    let initial_rows = cli.rows.unwrap_or(settings.initial_rows) as f32;
    let pad = cli
        .profile
        .as_deref()
        .and_then(|name| settings.profile(name))
        .unwrap_or_else(|| settings.default_profile())
        .padding
        .unwrap_or(settings.padding);
    let app = match App::new(hwnd, settings, dpi, notify, warnings.clone()) {
        Ok(a) => a,
        Err(e) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            msgbox(&format!("Could not initialise rendering: {e}"));
            return None;
        }
    };
    let first = WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        w.push((hwnd.0 as isize, Rc::new(RefCell::new(Some(app)))));
        w.len() == 1
    });
    let place = extra.place;
    let adopt = extra.adopt.take();
    let quiet = extra.quiet;

    // Size the window to the requested grid (or the remembered placement).
    unsafe {
        let scale = dpi / 96.0;
        let (cw, ch, tb) = with_app(|a| (a.renderer.metrics.cell_w, a.renderer.metrics.cell_h, a.titlebar_h())).unwrap();
        let edge = with_app(|a| a.tab_edge().to_owned()).unwrap_or_default();
        let side = matches!(edge.as_str(), "left" | "right");
        let pad_px = (pad * scale).round();
        let client_w = initial_cols * cw
            + 2.0 * pad_px
            + if side { with_app(|a| (a.settings.sidebar_width as f32 * scale).round()).unwrap_or_default() } else { 0. };
        let client_h = tb + initial_rows * ch + 2.0 * pad_px + if edge == "bottom" { (36. * scale).round() } else { 0. };
        let mut rc = RECT { left: 0, top: 0, right: client_w.ceil() as i32, bottom: client_h.ceil() as i32 };
        let _ = AdjustWindowRectExForDpi(&mut rc, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi as u32);
        let outer_w = rc.right - rc.left;
        let outer_h = rc.bottom; // no caption: only the bottom border adds height
        let restored = if place.is_some() {
            place.map(|(x, y, w, h)| (x, y, w, h, false))
        } else if cli.cols.is_none() && cli.rows.is_none() {
            load_window_state()
        } else {
            None
        };
        let mut maximize = false;
        match restored {
            Some((x, y, w, h, m)) => {
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                maximize = m;
            }
            None => {
                let _ = SetWindowPos(hwnd, None, 0, 0, outer_w, outer_h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                // Centre on the monitor under the cursor.
                let mut cur = POINT::default();
                let _ = GetCursorPos(&mut cur);
                let mon = MonitorFromPoint(cur, MONITOR_DEFAULTTOPRIMARY);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                if GetMonitorInfoW(mon, &mut mi).as_bool() {
                    let wa = mi.rcWork;
                    let x = wa.left + ((wa.right - wa.left) - outer_w) / 2;
                    let y = wa.top + ((wa.bottom - wa.top) - outer_h) / 2;
                    let _ = SetWindowPos(hwnd, None, x.max(wa.left), y.max(wa.top), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
        }
        dwm_setup(hwnd);
        DragAcceptFiles(hwnd, true);
        set_blink_timer(hwnd, with_app(|a| a.settings.cursor_blink_rate).unwrap_or(530));
        if !TEST_MODE.get() {
            with_app(|app| {
                app.watch = crate::watch::Watch::start(hwnd).ok();
                if app.settings.session_recovery && !app.recovery.off {
                    app.claude_watch = crate::watch::Watch::claude(hwnd).ok();
                }
                if app.watch.is_none() {
                    app.toast("Settings watcher unavailable. Use Reload settings for external edits.");
                }
            });
            if crate::live::installed() {
                post_event(hwnd.0 as isize, INSTALLED);
            }
        }
        with_app(App::arm_animation);

        with_app(|a| {
            a.on_size_pub();
            a.recovery.off = crate::recovery::disabled() || TEST_MODE.with(|t| t.get()) || cli.dump.is_some();
            if resuming {
                return;
            }
            if let Some(d) = adopt {
                a.adopt_tab(d, 0);
                return;
            }
            let wants_session = (first || cli.forwarded_launch)
                && a.resumes_on_launch()
                && !cli.embedding
                && cli.profile.is_none()
                && cli.dir.is_none()
                && cli.command.is_none()
                && !TEST_MODE.with(|t| t.get());
            let restored = if let Some(id) = &cli.restore {
                a.recover(id)
            } else if wants_session && !first {
                crate::recovery::take_closed().is_some_and(|s| a.restore_session(&s))
            } else if wants_session {
                crate::recovery::latest()
                    .or_else(|| crate::session::load_from(&crate::session::default_path()))
                    .is_some_and(|s| a.restore_session(&s))
            } else {
                false
            };
            a.handoff_dump = cli.dump.clone().map(std::path::PathBuf::from);
            if a.handoff_dump.is_some() {
                SetTimer(Some(hwnd), TIMER_HANDOFF_POKE, 1500, None);
            }
            let adopted = cli.embedding && a.adopt_handoffs() > 0;
            if !restored && !adopted {
                a.new_tab(cli.profile.as_deref(), cli.dir.clone(), cli.command.as_deref());
            }
            a.checkpoint(false);
            if let Some(w) = a.warnings.first().cloned() {
                a.toast(&w);
            }
        });
        let (want_max, want_full) = if place.is_some() {
            (false, false)
        } else {
            with_app(|a| crate::geom::launch_flags(&a.settings.launch_mode, maximize)).unwrap_or((maximize, false))
        };
        if show && quiet {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        } else if show {
            let _ = ShowWindow(hwnd, if want_max { SW_SHOWMAXIMIZED } else { SW_SHOW });
            if want_full {
                with_app(|a| a.run_action(wt_config::Action::ToggleFullscreen));
            }
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
        }
    }
    Some(hwnd)
}

pub fn msgbox(text: &str) {
    let t = wide(text);
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), w!("wt-rs"), MB_OK | MB_ICONERROR);
    }
}
