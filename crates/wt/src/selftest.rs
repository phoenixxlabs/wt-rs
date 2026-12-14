//! Headless end-to-end self test: real App, real ConPTY shells, hidden window,
//! offscreen PNG rendering. Never shows anything on screen.

use crate::app::*;
use crate::input::MouseButton;
use crate::pane::*;
use crate::render::*;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use wt_config::{Action, Settings, SplitDirection};

fn pump(app: &mut App, ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                match msg.message {
                    WM_APP_WAKE => {
                        app.clear_wakes();
                        app.process_events();
                    }
                    WM_APP_PANE_EXIT => app.on_pane_exit(msg.wParam.0 as u32, msg.lParam.0 as u32),
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The split structure of a layout, without pane ids.
fn shape(n: &crate::layout::Node) -> String {
    match n {
        crate::layout::Node::Leaf(_) => "L".into(),
        crate::layout::Node::Split { axis, a, b, .. } => format!("({:?} {} {})", axis, shape(a), shape(b)),
    }
}

fn screen_text(app: &App, id: u32) -> String {
    let p = &app.panes[&id];
    let t = p.term.lock().unwrap();
    let mut s = String::new();
    for y in 0..t.rows {
        let r = t.view_row(y);
        s.push_str(t.row_text(&r, 0, r.cells.len() - 1).trim_end());
        s.push('\n');
    }
    s
}

fn wait_for(app: &mut App, id: u32, needle: &str, ms: u64) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        pump(app, 50);
        if !app.panes.contains_key(&id) {
            return false;
        }
        if screen_text(app, id).contains(needle) {
            return true;
        }
    }
    false
}

/// Draw the app offscreen and return the pixels (BGRA, premultiplied, `w * 4` bytes per row).
fn render_pixels(app: &App, w: u32, h: u32) -> Result<Vec<u8>, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        let bitmap = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).map_err(|e| e.to_string())?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt: ID2D1RenderTarget = app.renderer.d2d.CreateWicBitmapRenderTarget(&bitmap, &props).map_err(|e| e.to_string())?;
        let target = Target::new(rt.clone()).map_err(|e| e.to_string())?;
        rt.BeginDraw();
        app.draw_all(&target);
        rt.EndDraw(None, None).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        bitmap.CopyPixels(std::ptr::null(), w * 4, &mut buf).map_err(|e| e.to_string())?;
        Ok(buf)
    }
}

fn render_png(app: &App, w: u32, h: u32, path: &str) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        let bitmap = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).map_err(|e| e.to_string())?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let rt: ID2D1RenderTarget = app.renderer.d2d.CreateWicBitmapRenderTarget(&bitmap, &props).map_err(|e| e.to_string())?;
        let target = Target::new(rt.clone()).map_err(|e| e.to_string())?;
        rt.BeginDraw();
        app.draw_all(&target);
        rt.EndDraw(None, None).map_err(|e| e.to_string())?;

        let stream = wic.CreateStream().map_err(|e| e.to_string())?;
        let wpath: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        stream.InitializeFromFilename(PCWSTR(wpath.as_ptr()), GENERIC_WRITE.0).map_err(|e| e.to_string())?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).map_err(|e| e.to_string())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache).map_err(|e| e.to_string())?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut()).map_err(|e| e.to_string())?;
        let frame = frame.ok_or("no frame")?;
        frame.Initialize(None).map_err(|e| e.to_string())?;
        frame.SetSize(w, h).map_err(|e| e.to_string())?;
        let mut fmt = GUID_WICPixelFormat32bppPBGRA;
        frame.SetPixelFormat(&mut fmt).map_err(|e| e.to_string())?;
        frame.WriteSource(&bitmap, std::ptr::null()).map_err(|e| e.to_string())?;
        frame.Commit().map_err(|e| e.to_string())?;
        enc.Commit().map_err(|e| e.to_string())?;
    }
    Ok(())
}

struct Report {
    lines: Vec<String>,
    checks: usize,
    failed: usize,
}
impl Report {
    fn check(&mut self, name: &str, ok: bool) {
        self.checks += 1;
        self.lines.push(format!("{} {}", if ok { "PASS" } else { "FAIL" }, name));
        if !ok {
            self.failed += 1;
        }
    }
}

pub fn run(out: &str) -> Result<String, String> {
    crate::wnd::TEST_MODE.set(true);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut r = Report { lines: vec![], checks: 0, failed: 0 };
    let hwnd = crate::wnd::create_window()?; // never shown
    let mut settings = Settings::default();
    settings.finalize();
    settings.padding = 8.0;
    // WT_SELFTEST_SCHEME renders the same scene in another colour scheme (for visual review).
    if let Ok(name) = std::env::var("WT_SELFTEST_SCHEME") {
        settings.color_scheme = name;
        for p in settings.profiles.iter_mut() {
            p.color_scheme = None;
        }
    }
    // WT_SELFTEST_OPACITY=70 (with WT_SELFTEST_BACKDROP=mica) renders a translucent window.
    if let Some(o) = std::env::var("WT_SELFTEST_OPACITY").ok().and_then(|v| v.parse::<u8>().ok()) {
        settings.window_opacity = o;
    }
    if let Ok(b) = std::env::var("WT_SELFTEST_BACKDROP") {
        settings.backdrop = b;
    }
    let notify = Notify::new();
    notify.hwnd.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
    let mut app = App::new(hwnd, settings, 96.0, notify, vec![])?;
    app.recovery.off = true;
    app.width = 1100.0;
    app.height = 640.0;
    let cmd_profile = app.settings.profiles.iter().find(|p| p.name == "Command Prompt").map(|p| p.guid.clone());
    r.check("detected at least one profile", !app.settings.profiles.is_empty());
    r.check("command prompt profile exists", cmd_profile.is_some());

    // --- tab 1 with a split
    app.new_tab(cmd_profile.as_deref(), None, None);
    r.check("first tab created", app.tabs.len() == 1 && app.panes.len() == 1);
    let p1 = app.tabs[0].focus;
    // Hold the parser until the maintenance tick returns. A blocking lock
    // would time out here and leave the whole window unable to take input.
    {
        let term = app.panes[&p1].term.clone();
        let (locked, ready) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let _guard = term.lock().unwrap();
            locked.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(2)).is_ok()
        });
        ready.recv().unwrap();
        let enabled = app.settings.session_recovery;
        app.settings.session_recovery = true;
        app.recovery.off = false;
        app.maintenance(crate::recovery::SAVE);
        app.recovery.off = true;
        app.settings.session_recovery = enabled;
        let _ = release.send(());
        r.check("maintenance skips a busy terminal without blocking input", writer.join().unwrap());
    }
    pump(&mut app, 800);
    app.send_input(b"echo marker-one && ver\r");
    r.check("shell output reaches the grid", wait_for(&mut app, p1, "marker-one", 6000));

    app.run_action(Action::SplitPane { direction: SplitDirection::Right, profile: cmd_profile.clone() });
    r.check("split creates second pane", app.panes.len() == 2 && app.rects.len() == 2);
    let p2 = app.tabs[0].focus;
    r.check("focus moved to the new pane", p2 != p1);
    let (r1, r2) = (app.panes[&p1].rect, app.panes[&p2].rect);
    r.check("panes are side by side without overlap", r1.x + r1.w <= r2.x && (r1.h - r2.h).abs() < 1.0);
    pump(&mut app, 800);
    app.send_input(b"echo marker-two\r");
    r.check("second pane receives input", wait_for(&mut app, p2, "marker-two", 6000));
    r.check("first pane is unaffected", !screen_text(&app, p1).contains("marker-two"));

    // --- focus follows the mouse (setting)
    {
        let (a, b) = (app.panes[&p1].rect, app.panes[&p2].rect);
        let centre = |q: Rect| (q.x + q.w / 2.0, q.y + q.h / 2.0);
        app.settings.focus_follow_mouse = false;
        let (x, y) = centre(a);
        app.on_mouse_move(x, y);
        r.check("hovering does not move focus when the setting is off", app.tabs[0].focus == p2);
        app.settings.focus_follow_mouse = true;
        app.on_mouse_move(x, y);
        r.check("focusFollowMouse: hovering the first pane focuses it", app.tabs[0].focus == p1);
        let (x, y) = centre(b);
        app.on_mouse_move(x, y);
        r.check("focusFollowMouse: and back to the second", app.tabs[0].focus == p2);
        app.settings.focus_follow_mouse = false;
    }

    // Pane sizes match the PTY grid.
    let (cols2, rows2) = (app.panes[&p2].cols, app.panes[&p2].rows);
    {
        let t = app.panes[&p2].term.lock().unwrap();
        r.check("terminal grid matches pane size", t.cols == cols2 && t.rows == rows2);
    }

    // --- focus movement + bottom split
    app.run_action(Action::MoveFocus(wt_config::Direction::Left));
    r.check("alt+left style focus move", app.tabs[0].focus == p1);
    app.run_action(Action::SplitPane { direction: SplitDirection::Down, profile: cmd_profile.clone() });
    r.check("nested split makes three panes", app.panes.len() == 3 && app.rects.len() == 3);
    pump(&mut app, 600);

    // --- selection by mouse drag in pane 2, then copy text
    let p2rect = app.panes[&p2].rect;
    let (cw, ch) = app.cell_size();
    let pad = app.pane_pad(&app.panes[&p2]);
    // find the row with marker-two
    let rows: Vec<String> = screen_text(&app, p2).lines().map(|s| s.to_string()).collect();
    let row_idx = rows.iter().position(|l| l.contains("echo marker-two")).unwrap_or(0);
    app.on_mouse_down(MouseButton::Left, p2rect.x + pad + cw * 0.5, p2rect.y + pad + ch * (row_idx as f32 + 0.5));
    app.on_mouse_move(p2rect.x + pad + cw * 40.5, p2rect.y + pad + ch * (row_idx as f32 + 0.5));
    app.on_mouse_up(MouseButton::Left, p2rect.x + pad + cw * 40.5, p2rect.y + pad + ch * (row_idx as f32 + 0.5));
    let sel = app.panes[&p2].selection_text().unwrap_or_default();
    r.check("mouse drag selects text", sel.contains("echo marker-two"));
    r.lines.push(format!("     selected: {:?}", sel));

    // --- tabs
    app.new_tab(cmd_profile.as_deref(), None, None);
    r.check("second tab created and active", app.tabs.len() == 2 && app.active == 1);
    let p4 = app.tabs[1].focus;
    pump(&mut app, 800);
    app.send_input(b"title tab-two-title\r");
    pump(&mut app, 500);
    app.run_action(Action::PrevTab);
    r.check("prev tab switches", app.active == 0);
    app.run_action(Action::NextTab);
    r.check("next tab switches", app.active == 1);
    let tl = app.tab_layout();
    r.check("tab layout has a rect per tab", tl.tabs.len() == 2 && tl.closes.len() == 2);
    r.check("hit test: first tab", app.hit_test(tl.tabs[0].x + 20.0, tl.tabs[0].y + 8.0) == Hit::Tab(0));
    r.check("hit test: close button", app.hit_test(tl.closes[1].x + 3.0, tl.closes[1].y + 3.0) == Hit::TabClose(1));
    r.check("hit test: new tab button", app.hit_test(tl.plus.x + 5.0, tl.plus.y + 5.0) == Hit::NewTab);
    r.check("hit test: caption close", app.hit_test(tl.close.x + 5.0, 5.0) == Hit::Close);
    r.check("hit test: empty title bar is draggable", app.hit_test(tl.dropdown.x + tl.dropdown.w + 60.0, 10.0) == Hit::Caption);
    r.check("hit test: below title bar is not chrome", app.hit_test(300.0, 200.0) == Hit::None);

    let full = "A long title with spaces and \u{65e5}\u{672c}\u{8a9e} / ".repeat(5);
    app.tabs[0].custom_title = Some(full.clone());
    let tab = app.tab_layout().tabs[0];
    app.on_mouse_move(tab.x + 20.0, tab.y + 8.0);
    r.check("title hint waits for dwell", app.visible_tab_hint().is_none());
    if let Some((_, since, _)) = &mut app.tab_hint {
        *since -= std::time::Duration::from_secs(1);
    }
    app.tick_tab_hint();
    r.check("inactive tab shows complete Unicode title", app.visible_tab_hint() == Some((0, full)));
    app.on_mouse_move(300.0, 200.0);
    r.check("leaving tab dismisses hint", app.visible_tab_hint().is_none());
    app.tabs[0].custom_title = None;

    for edge in ["left", "right", "bottom", "top"] {
        app.settings.tab_position = edge.into();
        app.relayout();
        let bar = app.tab_layout();
        let c = app.content_rect();
        let tab = bar.tabs[1];
        let (x, y) = (tab.x + 12., tab.y + 10.);
        r.check(
            &format!("{edge} strip, drop and client bounds"),
            app.hit_test(x, y) == Hit::Tab(1)
                && app.over_tab_strip(x, y)
                && app.drop_index(x, y) == 1
                && !c.contains(x, y)
                && app.hit_test(bar.plus.x + 5., bar.plus.y + 5.) == Hit::NewTab,
        );
    }

    // --- scrollback + scrolling
    app.send_input(b"for /L %i in (1,1,200) do @echo line-%i\r");
    wait_for(&mut app, p4, "line-200", 8000);
    {
        let sb = app.panes[&p4].term.lock().unwrap().scrollback_len();
        r.check("scrollback accumulates", sb > 100);
    }
    app.on_wheel(120, 500.0, 300.0);
    r.check("wheel scrolls the view back", app.panes[&p4].term.lock().unwrap().display_offset > 0);
    app.run_action(Action::ScrollToBottom);
    r.check("scroll to bottom", app.panes[&p4].term.lock().unwrap().display_offset == 0);

    app.on_wheel(40, 500., 300.);
    r.check("precision wheel moves one row", app.panes[&p4].term.lock().unwrap().display_offset == 1);
    app.on_wheel(-40, 500., 300.);
    r.check("reverse precision wheel returns to bottom", app.panes[&p4].term.lock().unwrap().display_offset == 0);
    // --- find
    app.run_action(Action::Find);
    for c in "line-15".chars() {
        app.on_char(c as u16, false);
    }
    let n = app.panes[&p4].find.as_ref().map_or(0, |f| f.matches.len());
    r.check("find locates matches", n >= 10);
    app.run_action(Action::FindPrev);
    let moved = app.panes[&p4].term.lock().unwrap().display_offset;
    r.lines.push(format!("     find: {n} matches, view offset {moved}"));
    app.overlay = Overlay::None;
    app.panes.get_mut(&p4).unwrap().find = None;

    // --- pane close collapses layout
    app.run_action(Action::PrevTab);
    let before = app.rects.len();
    let victim = app.tabs[0].focus;
    app.close_pane(victim);
    r.check("closing a pane collapses the split", app.rects.len() == before - 1 && !app.panes.contains_key(&victim));

    // --- broadcast
    app.run_action(Action::ToggleBroadcast);
    app.send_input(b"echo bcast-test\r");
    let ids = app.tab_panes(0);
    let mut all = true;
    for id in &ids {
        all &= wait_for(&mut app, *id, "bcast-test", 5000);
    }
    r.check("broadcast reaches every pane in the tab", all);
    app.run_action(Action::ToggleBroadcast);

    // --- render main picture
    app.relayout();
    pump(&mut app, 300);
    app.toast("wt-rs self test");
    render_png(&app, 1100, 640, out)?;
    r.lines.push(format!("     wrote {out}"));

    // --- palette overlay
    app.run_action(Action::CommandPalette);
    for c in "split".chars() {
        app.on_char(c as u16, false);
    }
    let vis = app.list_visible().len();
    r.check("palette filters entries", (3..20).contains(&vis));
    let pal = format!("{}.palette.png", out.trim_end_matches(".png"));
    render_png(&app, 1100, 640, &pal)?;
    r.lines.push(format!("     wrote {pal}"));
    app.on_key_down(VK_ESCAPE_U16);
    r.check("escape closes the palette", matches!(app.overlay, Overlay::None));

    // --- rename tab
    app.run_cmd(Cmd::RenameTabAt(0));
    for _ in 0..30 {
        app.on_key_down(VK_BACK_U16);
        app.on_char(8, false); // the WM_CHAR Windows would deliver after the key
    }
    for c in "renamed".chars() {
        app.on_char(c as u16, false);
    }
    app.on_key_down(VK_RETURN_U16);
    app.on_char(13, false);
    r.check("tab can be renamed", app.tab_title(0) == "renamed");

    // --- tab width modes (two tabs with known short titles: "renamed" and "tab-two-title")
    {
        let widths = |app: &mut App, mode: &str| -> Vec<f32> {
            app.settings.tab_width_mode = mode.into();
            app.tab_layout().tabs.iter().map(|t| t.w).collect()
        };
        let active = app.active;
        let other = 1 - active.min(1);
        let w_equal = widths(&mut app, "equal");
        let w_compact = widths(&mut app, "compact");
        let w_title = widths(&mut app, "titleLength");
        widths(&mut app, "equal");
        r.check("tabWidthMode equal: every tab the same width", w_equal.len() == 2 && w_equal[0] == w_equal[1]);
        r.check("tabWidthMode compact: the active tab is wider than the other", w_compact[active] > w_compact[other]);
        r.check("tabWidthMode titleLength: a longer title gets a wider tab", w_title[1] > w_title[0] && w_title[0] != w_equal[0]);
    }

    // --- tab colours
    {
        let ch = app.chrome();
        let auto0 = app.tab_hue(&ch, 0);
        let auto1 = app.tab_hue(&ch, 1);
        r.check("tabs get different automatic colours", auto0 != auto1);
        let teal = wt_term::Rgb::from_hex("#12A594");
        app.run_cmd(Cmd::TabColorMenu(1));
        let picker_ok = matches!(&app.overlay, Overlay::List { items, .. } if items.len() == TAB_COLORS.len() + 1 && matches!(items[0].1, Cmd::SetTabColor(1, None)));
        r.check("tab colour picker lists automatic + every fixed colour", picker_ok);
        let png = format!("{}.tabcolor.png", out.trim_end_matches(".png"));
        render_png(&app, 1100, 640, &png)?;
        r.lines.push(format!("     wrote {png}"));
        app.on_key_down(VK_ESCAPE_U16);
        app.run_cmd(Cmd::SetTabColor(1, teal));
        r.check("a chosen colour is used for that tab", app.tab_hue(&app.chrome(), 1) == teal.unwrap());
        r.check("other tabs keep their automatic colour", app.tab_hue(&app.chrome(), 0) == auto0);
        app.run_cmd(Cmd::SetTabColor(1, None));
        r.check("Automatic restores the scheme colour", app.tab_hue(&app.chrome(), 1) == auto1);
    }

    // A shell OSC title must not displace the explicit tab or profile name.
    let first = app.tabs[0].id;
    let second = app.tabs[1].id;
    let pane = app.tabs[0].focus;
    let saved = app.panes[&pane].eff.profile.tab_title.clone();
    app.panes.get_mut(&pane).unwrap().eff.profile.tab_title = Some("Build profile".into());
    app.panes[&pane].term.lock().unwrap().advance(b"\x1b]0;cmd.exe\x07");
    r.check("custom name overrides shell and profile", app.tab_title(0) == "renamed");
    app.run_cmd(Cmd::ResetTitle(first));
    r.check("reset name reveals profile override", app.tab_title(0) == "Build profile");
    app.panes.get_mut(&pane).unwrap().eff.profile.tab_title = saved;
    app.commit_name(first, &NameTarget::Tab, "renamed");
    app.switch_tab(0);
    let g = app.groups_button();
    app.on_mouse_down(MouseButton::Left, g.x + 12., g.h / 2.);
    app.on_mouse_up(MouseButton::Left, g.x + 12., g.h / 2.);
    r.check("Groups caption opens session groups", matches!(&app.overlay,Overlay::Sessions(p) if p.groups));
    app.on_key_down(VK_RETURN_U16);
    app.on_char(13, false);
    r.check(
        "picker creates New Group without prompting",
        matches!(app.overlay, Overlay::None) && app.tabs[0].group.as_deref() == Some("New Group"),
    );
    app.run_cmd(Cmd::Group(app.tabs[0].id, GroupAction::Rename));
    for c in "PhoenixxLabs".chars() {
        app.on_char(c as u16, false);
    }
    app.on_key_down(VK_RETURN_U16);
    app.on_char(13, false);
    r.check("create named group from picker", app.tabs[0].group.as_deref() == Some("PhoenixxLabs"));
    let focus = app.tabs[app.active].id;
    app.open_groups();
    app.on_key_down(VK_RETURN_U16);
    app.on_char(13, false);
    r.check(
        "add open tabs picker targets second tab",
        matches!(&app.overlay,Overlay::Sessions(p) if matches!(p.rows[1].cmd,Cmd::Group(_,GroupAction::Add(id)) if id==second)),
    );
    app.on_key_down(VK_RETURN_U16);
    app.on_char(13, false);
    app.open_groups();
    r.check("group directory lists both members",matches!(&app.overlay,Overlay::Sessions(p) if p.rows.iter().filter(|row|matches!(row.cmd,Cmd::Group(_,GroupAction::Visit))).count()==2));
    render_png(&app, 1100, 640, &format!("{}.groups.png", out.trim_end_matches(".png")))?;
    if let Overlay::Sessions(p) = &app.overlay {
        let l = p.layout(&app);
        let member = l.rows[p.actions + 1].1;
        let (tx, ty) = (member.x + 90., member.y + member.h / 2.);
        app.on_mouse_down(MouseButton::Left, tx, ty);
        app.on_mouse_up(MouseButton::Left, tx, ty);
        r.check(
            "directory terminal title opens inline editor",
            app.double_click_name(tx, ty)
                && matches!(&app.overlay,Overlay::InlineEdit(e) if e.id==first && e.panel.is_some() && matches!(e.target,NameTarget::Tab)),
        );
        app.on_mouse_up(MouseButton::Left, tx, ty);
        app.on_char('Z' as u16, false);
        app.on_key_down(VK_ESCAPE_U16);
        app.on_char(27, false);
        app.tick_fold(std::time::Instant::now() + std::time::Duration::from_secs(10));
        r.check(
            "Escape cancels terminal rename without switching or closing directory",
            app.tab_title(0) == "renamed" && app.tabs[app.active].id == focus && matches!(app.overlay, Overlay::Sessions(_)),
        );
        let rect = l.rows.iter().find(|(i, _)| matches!(&app.overlay,Overlay::Sessions(p) if *i==p.actions)).unwrap().1;
        let (x, y) = (rect.x + 48. * app.scale(), rect.y + rect.h * 0.75);
        app.on_mouse_down(MouseButton::Left, x, y);
        app.on_mouse_up(MouseButton::Left, x, y);
        r.check("double click directory group name", app.double_click_name(x, y));
        r.check(
            "directory editor stays in the folder row",
            matches!(&app.overlay,Overlay::InlineEdit(e) if e.panel.is_some() && app.pending_fold.is_none()),
        );
        app.on_mouse_up(MouseButton::Left, x, y);
        app.on_char('Z' as u16, false);
        app.on_key_down(VK_ESCAPE_U16);
        app.on_char(27, false);
        r.check("escape leaves group name unchanged", app.tabs[..2].iter().all(|t| t.group.as_deref() == Some("PhoenixxLabs")));
        app.open_groups();
        for folded in [true, false] {
            app.on_mouse_down(MouseButton::Left, x, y);
            app.on_mouse_up(MouseButton::Left, x, y);
            app.flush_fold();
            r.check(
                "directory click toggles children",
                matches!(&app.overlay,Overlay::Sessions(p) if p.visible(&app).len()==p.actions+if folded{1}else{3}),
            );
        }
        app.on_mouse_down(MouseButton::Right, x, y);
        app.on_mouse_up(MouseButton::Right, x, y);
        r.check("directory group context menu", matches!(app.overlay, Overlay::Menu { .. }));
    }
    app.on_key_down(VK_ESCAPE_U16);
    app.on_char(27, false);
    r.check(
        "join group preserves active terminal and matches accent",
        app.tabs[app.active].id == focus && app.tab_hue(&app.chrome(), 0) == app.tab_hue(&app.chrome(), 1),
    );
    {
        app.open_groups();
        for c in "PHOENIXX".chars() {
            app.on_char(c as u16, false);
        }
        r.check("group search matches both members by group name", matches!(&app.overlay,Overlay::Sessions(p) if p.visible(&app).len()==3));
        app.on_key_down(VK_ESCAPE_U16);
        let dir = std::env::temp_dir().join(format!(
            "wt-library-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
        app.session_library(&dir, false);
        r.check("empty library keeps save available",matches!(&app.overlay,Overlay::Sessions(p) if p.rows.len()==p.actions && p.rows.iter().any(|row|matches!(row.cmd,Cmd::Recovery(crate::recovery::Action::Save)))));
        for name in ["frontend", "build-tools", "release-review"] {
            crate::recovery::save_named(&dir, name, &app.session()).map_err(|e| e.to_string())?;
        }
        app.session_library(&dir, false);
        render_png(&app, 1100, 640, &format!("{}.saved.png", out.trim_end_matches(".png")))?;
        r.check(
            "saved session metadata shows tab count",
            matches!(&app.overlay,Overlay::Sessions(p) if p.rows.iter().filter(|row|row.detail.contains("2 tabs")).count()==3),
        );
        let (w, h) = (app.width, app.height);
        app.width = 360.;
        app.height = 202.;
        app.on_wheel(-120, 150., 140.);
        r.check("compact library scrolls and stays in bounds",matches!(&app.overlay,Overlay::Sessions(p) if {let l=p.layout(&app);l.first==1 && l.rows.iter().all(|(_,b)|b.x+b.w<=app.width && b.y+b.h<=app.height)}));
        app.width = w;
        app.height = h;
        app.session_library(&dir, true);
        for c in "build".chars() {
            app.on_char(c as u16, false);
        }
        if let Overlay::Sessions(p) = &app.overlay {
            let l = p.layout(&app);
            if let Some((_, b)) = l.rows.first() {
                app.on_mouse_down(MouseButton::Left, b.x + 8., b.y + 8.);
                app.on_mouse_up(MouseButton::Left, b.x + 8., b.y + 8.);
            }
        }
        r.check(
            "filtered delete asks for confirmation for the selected save",
            matches!(&app.overlay,Overlay::Confirm{message,..} if message.contains("build-tools")),
        );
        app.on_key_down(VK_ESCAPE_U16);
        r.check("cancel preserves all saved sessions", std::fs::read_dir(&dir).is_ok_and(|files| files.count() == 3));
        app.show_library(&dir, false, true);
        r.check("Recently Closed excludes named sessions", matches!(&app.overlay,Overlay::Sessions(p) if p.rows.len()==p.actions));
        let recent = dir.join("point-tab.0123456789abcdef.wrs");
        std::fs::copy(dir.join("point-frontend.wrs"), &recent).map_err(|e| e.to_string())?;
        app.show_library(&dir, false, true);
        r.check(
            "recent tab has a restore action",
            matches!(&app.overlay,Overlay::Sessions(p) if p.rows.len()==p.actions+1 &&
            matches!(&p.rows[p.actions].cmd,Cmd::Recovery(crate::recovery::Action::Restore(id)) if id=="tab.0123456789abcdef")),
        );
        app.show_library(&dir, true, true);
        r.check(
            "recent removal requires confirmation",
            matches!(&app.overlay,Overlay::Sessions(p) if
            matches!(&p.rows[p.actions].cmd,Cmd::ConfirmRecovery(_,crate::recovery::Action::Delete(id)) if id=="tab.0123456789abcdef")),
        );
        app.overlay = Overlay::None;
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    }
    app.commit_name(first, &NameTarget::Group("PhoenixxLabs".into()), "Development");
    r.check("group rename reaches every member", app.tabs[..2].iter().all(|t| t.group.as_deref() == Some("Development")));
    app.commit_name(first, &NameTarget::Group("Development".into()), "PhoenixxLabs");
    let handoff: Vec<Tab> = serde_json::from_slice(&serde_json::to_vec(&app.tabs).unwrap()).unwrap();
    r.check(
        "live handoff preserves groups and custom names",
        handoff[0].custom_title.as_deref() == Some("renamed") && handoff[..2].iter().all(|t| t.group.as_deref() == Some("PhoenixxLabs")),
    );
    app.open_tab_menu(0, app.tab_layout().tabs[0]);
    render_png(&app, 1100, 640, &format!("{}.context.png", out.trim_end_matches(".png")))?;
    let (w, h) = (app.width, app.height);
    app.width = 360.;
    app.height = 220.;
    let menu = app.menu_layout().unwrap();
    r.check(
        "compact menu fits and all actions are reachable",
        menu.panel.y + menu.panel.h <= app.height
            && menu.rows.iter().enumerate().all(|(i, row)| app.menu_item_at(row.x + row.w / 2., row.y + row.h / 2.) == Some(i)),
    );
    render_png(&app, 360, 220, &format!("{}.compact.png", out.trim_end_matches(".png")))?;
    app.width = w;
    app.height = h;
    app.overlay = Overlay::None;
    for edge in ["left", "right", "bottom", "top"] {
        app.settings.tab_position = edge.into();
        app.relayout();
        let tab = app.tab_layout().tabs[0];
        app.on_mouse_move(tab.x + 15., tab.y + 12.);
        if let Some((_, since, _)) = &mut app.tab_hint {
            *since -= std::time::Duration::from_secs(1);
        }
        app.tick_tab_hint();
        r.check(&format!("{edge} grouped title hint"), app.visible_tab_hint() == Some((0, "PhoenixxLabs\nrenamed".into())));
        render_png(&app, 1100, 640, &format!("{}.group-{edge}.png", out.trim_end_matches(".png")))?;
        app.dismiss_tab_hint();
        let l = app.tab_layout();
        let (x, y) = if app.vertical_tabs() {
            (tab.x + tab.w / 2., app.height - 16.)
        } else {
            (l.dropdown.x + l.dropdown.w + 12., tab.y + tab.h / 2.)
        };
        r.check(
            &format!("{edge} empty strip recognises context click"),
            app.empty_strip_at(x, y) && !app.empty_strip_at(tab.x + 15., tab.y + 12.),
        );
        app.open_strip_menu(x, y);
        let panel = app.menu_layout().unwrap().panel;
        r.check(
            &format!("{edge} strip menu fits"),
            panel.x >= 0. && panel.y >= 0. && panel.x + panel.w <= app.width && panel.y + panel.h <= app.height,
        );
        render_png(&app, 1100, 640, &format!("{}.strip-{edge}.png", out.trim_end_matches(".png")))?;
        app.overlay = Overlay::None;
        let destination = app.tab_layout().tabs[1];
        let (x, y) = (destination.x + destination.w * 0.85, destination.y + destination.h * 0.85);
        app.on_mouse_down(MouseButton::Left, tab.x + 15., tab.y + 12.);
        app.on_mouse_move(x, y);
        r.check(
            &format!("{edge} previews insertion before release"),
            app.drag_tab.is_some_and(|d| d.slot == Some(2)) && app.tabs[0].id == first,
        );
        app.on_mouse_up(MouseButton::Left, x, y);
        r.check(
            &format!("{edge} drag retains active shell and group"),
            app.tabs[1].id == first && app.active == 1 && app.tabs[1].group.as_deref() == Some("PhoenixxLabs"),
        );
        app.run_cmd(Cmd::PlaceBefore(first, false, Some(second)));
    }
    // Intermediate frame sizes must not interleave PTY redraws.
    {
        let id = app.tabs[app.active].focus;
        let width = app.width;
        let cols = app.panes[&id].cols;
        app.sizing_window = true;
        for step in 1..=20 {
            app.width = width - step as f32 * 10.;
            app.relayout();
        }
        r.check("drag previews preserve original PTY width", app.panes[&id].cols == cols);
        app.sizing_window = false;
        app.relayout();
        r.check("release commits final PTY width", app.panes[&id].cols < cols);
        app.width = width;
        app.relayout();
        app.run_cmd(Cmd::KeepRunning);
        r.check(
            "keeping live connections asks before hiding",
            matches!(app.overlay, Overlay::Confirm { yes: Cmd::ConfirmKeepRunning, .. }),
        );
        app.overlay = Overlay::None;
    }
    // --- remembering tabs (restoreLayout)
    {
        let s = app.session();
        let n0 = app.tabs.len();
        r.check("session lists every tab", s.tabs.len() == n0 && s.tabs[0].title.as_deref() == Some("renamed"));
        app.run_cmd(Cmd::SetTabColor(1, wt_term::Rgb::from_hex("#6E56CF")));
        let s = app.session();
        let path = std::env::temp_dir().join(format!("wt-rs-selftest-session-{}.json", std::process::id()));
        crate::session::save_to(&path, &s).map_err(|e| e.to_string())?;
        let back = crate::session::load_from(&path).ok_or("session did not load back")?;
        let _ = std::fs::remove_file(&path);
        r.check("session survives a trip through disk", back == s);
        let ok = app.restore_session(&back);
        r.check("restoring opens the tabs again", ok && app.tabs.len() == n0 * 2);
        r.check(
            "restored tab keeps its title and colour",
            app.tabs[n0].custom_title.as_deref() == Some("renamed") && app.tabs[n0 + 1].color == wt_term::Rgb::from_hex("#6E56CF"),
        );
        r.check("restored group keeps both named members", app.tabs[n0..n0 + 2].iter().all(|t| t.group.as_deref() == Some("PhoenixxLabs")));
        app.run_cmd(Cmd::Group(second, GroupAction::Join(None)));
        r.check(
            "removing one member preserves its shell and other members",
            app.tabs.last().is_some_and(|t| t.id == second && t.group.is_none()) && app.tabs[0].group.is_some(),
        );
        app.place_tabs(second, false, 1);
        let original: Vec<_> = app.tabs.iter().map(|t| t.id).collect();
        let active_id = app.tabs[app.active].id;
        app.run_cmd(Cmd::ChoosePosition(first, true));
        app.on_key_down(windows::Win32::UI::Input::KeyboardAndMouse::VK_END.0);
        app.on_key_down(VK_RETURN_U16);
        app.on_char(13, false);
        r.check(
            "move group collects scattered members and preserves focus",
            app.tabs[0].id == second
                && app.tabs[1].id == first
                && app.tabs[app.active].id == active_id
                && app.tabs[1..].iter().map(|t| t.id).eq(original[..original.len() - 1].iter().copied()),
        );
        let from = app.tab_layout().headers[0].1;
        let to = app.tab_layout().tabs[0];
        app.on_mouse_down(MouseButton::Left, from.x + 12., from.y + 12.);
        r.check("header drag targets entire group", app.drag_tab.is_some_and(|d| d.group));
        app.on_mouse_move(to.x + 8., to.y + 12.);
        app.on_mouse_up(MouseButton::Left, to.x + 8., to.y + 12.);
        r.check("group drag brings all members to front", app.tabs[0].id == first && app.tabs.last().unwrap().id == second);
        app.run_cmd(Cmd::PlaceBefore(first, true, None));
        app.run_cmd(Cmd::PlaceBefore(first, false, Some(second)));
        r.check("individual placement keeps member order", app.tabs.iter().map(|t| t.id).eq(original));
        app.run_cmd(Cmd::Group(first, GroupAction::Ungroup));
        r.check("ungrouping leaves all terminals open", app.tabs.len() == n0 * 2 && app.tabs.iter().all(|t| t.group.is_none()));
        app.toast = None;
        for edge in ["left", "right", "bottom", "top"] {
            app.settings.tab_position = edge.into();
            app.settings.sidebar_width = match edge {
                "left" => 96,
                "right" => 450,
                _ => 212,
            };
            app.relayout();
            let before: Vec<_> = app.tabs.iter().map(|t| (t.id, t.focus)).collect();
            app.switch_tab(0);
            let mark = |app: &mut App, i: usize| {
                app.begin_tab_drag(i, true, false, (0., 0.));
                app.on_mouse_up(MouseButton::Left, 0., 0.);
            };
            mark(&mut app, 2);
            r.check(
                &format!("{edge} Ctrl selects nonadjacent sessions"),
                app.marked.len() == 2 && app.marked.contains(&before[0].0) && app.marked.contains(&before[2].0),
            );
            let drag_button = |app: &mut App, button: usize| {
                let from = app.tab_layout().tabs[0];
                app.on_mouse_down(MouseButton::Left, from.x + 12., from.y + 12.);
                let dest = app.group_buttons(app.drag_tab.unwrap())[button];
                let (x, y) = (dest.x + dest.w / 2., dest.y + dest.h / 2.);
                app.on_mouse_move(x, y);
                app.on_mouse_up(MouseButton::Left, x, y);
            };
            drag_button(&mut app, 0);
            r.check(
                &format!("{edge} instant group creation"),
                matches!(app.overlay, Overlay::None)
                    && app.tabs[..2].iter().all(|t| t.group.as_deref() == Some("New Group"))
                    && app.marked.is_empty(),
            );
            let l = app.tab_layout();
            let (_, badge) = l.headers[0];
            r.check(&format!("{edge} category leaves profile dropdown aligned"), l.dropdown.h == l.plus.h && l.dropdown.y == l.plus.y);
            let source = l.tabs[2];
            app.on_mouse_down(MouseButton::Left, source.x + 10., source.y + 10.);
            app.on_mouse_move(badge.x + 8., badge.y + 9.);
            r.check(
                &format!("{edge} header accepts terminal drops"),
                app.drag_tab.is_some_and(|d| d.target == Some(GroupDrop::On(before[0].0))),
            );
            app.drag_tab = None;
            app.pressed = Hit::None;
            app.switch_tab(0);
            r.check(
                &format!("{edge} one header above two terminals"),
                l.headers.len() == 1
                    && badge.y + badge.h <= l.tabs[0].y
                    && if app.vertical_tabs() {
                        l.tabs[0].x > badge.x && l.tabs[1].y > l.tabs[0].y
                    } else {
                        badge.w >= l.tabs[0].w + l.tabs[1].w
                    },
            );
            if edge == "left" {
                let width = app.settings.sidebar_width;
                app.settings.sidebar_width = 228;
                app.relayout();
                render_png(&app, 1100, 640, &format!("{}.sidebar.png", out.trim_end_matches(".png")))?;
                app.settings.sidebar_width = width;
                app.relayout();
            }
            render_png(&app, 1100, 640, &format!("{}.tree-{edge}.png", out.trim_end_matches(".png")))?;
            let (x, y) = (badge.x + 30., badge.y + 10.);
            let prior = app.active;
            for (member, queued) in [(0, false), (1, true)] {
                app.switch_tab(2);
                let t = app.tab_layout().tabs[member];
                if queued {
                    app.on_mouse_down(MouseButton::Left, x, y);
                    app.on_mouse_up(MouseButton::Left, x, y);
                }
                let (tx, ty) = (t.x + t.w * 0.4, t.y + t.h * 0.5);
                app.on_mouse_down(MouseButton::Left, tx, ty);
                app.on_mouse_up(MouseButton::Left, tx, ty);
                app.tick_fold(std::time::Instant::now() + std::time::Duration::from_secs(10));
                r.check(
                    &format!("{edge} switch from outside group to member {member} keeps both tabs visible"),
                    app.active == member && app.pending_fold.is_none() && app.tab_layout().tabs[..2].iter().all(|r| r.w > 0.),
                );
                app.folded.clear();
            }
            app.switch_tab(prior);
            let active = app.tabs[app.active].id;
            let click = |app: &mut App| {
                app.on_mouse_down(MouseButton::Left, x, y);
                app.on_mouse_up(MouseButton::Left, x, y);
                app.tick_fold(std::time::Instant::now() + std::time::Duration::from_secs(10));
            };
            click(&mut app);
            let closed = app.tab_layout();
            r.check(
                &format!("{edge} single click hides only members and retains active shell"),
                closed.headers.len() == 1
                    && closed.tabs[..2].iter().all(|r| r.w == 0.)
                    && closed.tabs[2].w > 0.
                    && app.tabs[app.active].id == active
                    && app.tabs.len() == before.len()
                    && app.tabs.iter().all(|t| before.contains(&(t.id, t.focus))),
            );
            if edge == "right" {
                render_png(&app, 1100, 640, &format!("{}.collapsed.png", out.trim_end_matches(".png")))?;
            }
            app.on_mouse_down(MouseButton::Left, x, y);
            app.on_mouse_up(MouseButton::Left, x, y);
            app.double_click_name(x, y);
            app.on_mouse_up(MouseButton::Left, x, y);
            let field = app.group_text_rect(closed.headers[0].1, false);
            app.on_mouse_down(MouseButton::Left, field.x + 1., field.y + 8.);
            app.on_mouse_up(MouseButton::Left, field.x + 1., field.y + 8.);
            app.on_char('Z' as u16, false);
            r.check(
                &format!("{edge} caret edits closed group in place"),
                matches!(&app.overlay,Overlay::InlineEdit(e) if e.text=="ZNew Group"),
            );
            app.on_key_down(VK_ESCAPE_U16);
            app.on_char(27, false);
            r.check(
                &format!("{edge} escape retains collapsed state"),
                app.folded_at(0) && app.tabs[0].group.as_deref() == Some("New Group"),
            );
            click(&mut app);
            r.check(&format!("{edge} second single click expands group"), app.tab_layout().tabs[..2].iter().all(|r| r.w > 0.));
            app.on_mouse_down(MouseButton::Right, x, y);
            app.on_mouse_up(MouseButton::Right, x, y);
            r.check(&format!("{edge} group context menu"),matches!(&app.overlay,Overlay::Menu{items,..} if matches!(items[0].cmd,Some(Cmd::Group(_,GroupAction::Rename))) && items.iter().any(|item|matches!(item.cmd,Some(Cmd::Group(_,GroupAction::Ungroup))))));
            app.on_key_down(VK_ESCAPE_U16);
            app.on_char(27, false);
            app.on_mouse_down(MouseButton::Left, x, y);
            app.on_mouse_up(MouseButton::Left, x, y);
            r.check(&format!("{edge} double click group header"), app.double_click_name(x, y));
            app.on_mouse_up(MouseButton::Left, x, y);
            app.tick_fold(std::time::Instant::now() + std::time::Duration::from_secs(10));
            r.check(
                &format!("{edge} double click selects inline name without folding"),
                matches!(&app.overlay,Overlay::InlineEdit(e) if e.selected && e.text=="New Group" && e.panel.is_none())
                    && app.folded.is_empty(),
            );
            if edge == "right" {
                render_png(&app, 1100, 640, &format!("{}.editing.png", out.trim_end_matches(".png")))?;
            }
            for c in "Work".chars() {
                app.on_char(c as u16, false);
            }
            app.on_key_down(VK_RETURN_U16);
            app.on_char(13, false);
            r.check(
                &format!("{edge} creates group in strip order"),
                app.tabs[..2].iter().all(|t| t.group.as_deref() == Some("Work")) && app.tabs[1].id == before[2].0 && app.marked.is_empty(),
            );
            let tab = app.tab_layout().tabs[1];
            let (tx, ty) = (tab.x + 15., tab.y + tab.h / 2.);
            let id = app.tabs[1].id;
            let old_title = app.tabs[1].custom_title.clone();
            app.on_mouse_down(MouseButton::Left, tx, ty);
            app.on_mouse_up(MouseButton::Left, tx, ty);
            r.check(&format!("{edge} double click terminal title selects full name"),app.double_click_name(tx,ty) && matches!(&app.overlay,Overlay::InlineEdit(e) if e.id==id && e.selected && e.text==app.tab_title(1) && matches!(e.target,NameTarget::Tab)));
            app.on_mouse_up(MouseButton::Left, tx, ty);
            for c in "Build console".chars() {
                app.on_char(c as u16, false);
            }
            if edge == "right" {
                render_png(&app, 1100, 640, &format!("{}.tab-edit.png", out.trim_end_matches(".png")))?;
            }
            app.on_key_down(VK_RETURN_U16);
            app.on_char(13, false);
            r.check(
                &format!("{edge} tab rename preserves group and other titles"),
                app.tabs[1].id == id
                    && app.tab_title(1) == "Build console"
                    && app.tabs[1].group.as_deref() == Some("Work")
                    && app.tab_title(0) != "Build console",
            );
            app.run_cmd(Cmd::RenameTabAt(1));
            app.on_key_down(VK_BACK_U16);
            app.on_char(8, false);
            app.on_key_down(VK_RETURN_U16);
            app.on_char(13, false);
            r.check(&format!("{edge} clearing terminal name restores automatic title"), app.tabs[1].custom_title.is_none());
            app.tabs[1].custom_title = old_title;
            app.switch_tab(2);
            mark(&mut app, 3);
            app.open_groups();
            r.check(
                &format!("{edge} batch menu offers existing group"),
                matches!(&app.overlay,Overlay::Sessions(p) if p.rows.iter().any(|row|row.label=="Move 2 tabs to Work")),
            );
            app.overlay = Overlay::None;
            let from = app.tab_layout().tabs[2];
            app.on_mouse_down(MouseButton::Left, from.x + 12., from.y + 12.);
            let dest = app.tab_layout().tabs[0];
            let (x, y) = (dest.x + dest.w / 2., dest.y + dest.h / 2.);
            app.on_mouse_move(x, y);
            render_png(&app, 1100, 640, &format!("{}.drop-{edge}.png", out.trim_end_matches(".png")))?;
            app.on_mouse_up(MouseButton::Left, x, y);
            r.check(&format!("{edge} centre drop joins group"), app.tabs[..4].iter().all(|t| t.group.as_deref() == Some("Work")));
            mark(&mut app, 0);
            mark(&mut app, 1);
            mark(&mut app, 3);
            mark(&mut app, 3);
            r.check(&format!("{edge} toggle one selection"), app.marked.len() == 3);
            mark(&mut app, 3);
            drag_button(&mut app, 1);
            r.check(
                &format!("{edge} extract selection retires empty group"),
                app.tabs.iter().all(|t| t.group.is_none())
                    && app.tear_request.is_none()
                    && app.tabs.len() == before.len()
                    && before.iter().all(|&(id, pane)| app.tabs.iter().any(|t| t.id == id && t.focus == pane)),
            );
            app.place_tabs(before[1].0, false, 1);
            let from = app.tab_layout().tabs[0];
            app.on_mouse_down(MouseButton::Left, from.x + 12., from.y + 12.);
            let to = app.tab_layout().tabs[1];
            let (x, y) = (to.x + to.w / 2., to.y + to.h / 2.);
            app.on_mouse_move(x, y);
            app.on_mouse_up(MouseButton::Left, x, y);
            r.check(
                &format!("{edge} drop creates group immediately"),
                matches!(app.overlay, Overlay::None) && app.tabs[..2].iter().all(|t| t.group.as_deref() == Some("New Group")),
            );
            app.run_cmd(Cmd::Group(app.tabs[2].id, GroupAction::Create));
            r.check(
                &format!("{edge} distinct automatic group names"),
                app.tabs[2].group.as_deref() == Some("New Group 2") && app.tabs[0].group.as_deref() == Some("New Group"),
            );
            app.assign_group(&before.iter().map(|t| t.0).collect::<Vec<_>>(), None);
            app.open_groups();
            r.check(
                &format!("{edge} empty group disappears from directory"),
                matches!(&app.overlay,Overlay::Sessions(p) if p.rows.iter().all(|row|!row.label.contains("Work") && !row.detail.contains("Work"))),
            );
            app.overlay = Overlay::None;
            if app.vertical_tabs() {
                let height = app.height;
                app.height = app.caption_h() + 3. * app.tab_row_h();
                app.switch_tab(0);
                app.assign_group(&[before[3].0], Some("Far".into()));
                mark(&mut app, 1);
                let start = app.tab_layout().tabs[0];
                let dest = app.tab_layout().tabs[1];
                let (x, y) = (dest.x + dest.w / 2., dest.y + dest.h / 2.);
                app.on_mouse_down(MouseButton::Left, start.x + 10., start.y + 12.);
                app.on_mouse_move(x, y);
                app.on_wheel(-240, x, y);
                r.check(
                    &format!("{edge} scroll drag reaches offscreen group without switching shells"),
                    app.tabs[app.active].id == before[0].0 && app.drag_tab.is_some_and(|d| d.target == Some(GroupDrop::On(before[3].0))),
                );
                app.on_mouse_up(MouseButton::Left, x, y);
                r.check(
                    &format!("{edge} batch moves to destination in order"),
                    app.tabs.iter().map(|t| t.id).eq([before[2].0, before[3].0, before[0].0, before[1].0])
                        && app.tabs[1..].iter().all(|t| t.group.as_deref() == Some("Far"))
                        && app.tear_request.is_none(),
                );
                app.run_cmd(Cmd::Group(before[3].0, GroupAction::Ungroup));
                app.place_tabs(before[0].0, false, 0);
                app.place_tabs(before[1].0, false, 1);
                app.height = height;
                app.relayout();
            }
        }
        // a split tab comes back with its split
        app.active = 0;
        app.run_action(Action::SplitPane { direction: SplitDirection::Down, profile: None });
        let split_tab = app.active;
        let s2 = app.session();
        r.check("a split tab is saved with its layout", s2.tabs[split_tab].layout.is_some());
        let before = app.tabs.len();
        let ok = app.restore_session(&crate::session::Session { tabs: vec![s2.tabs[split_tab].clone()], active: 0 });
        let mut leaves = Vec::new();
        app.tabs[before].root.leaves(&mut leaves);
        let mut orig = Vec::new();
        app.tabs[split_tab].root.leaves(&mut orig);
        r.check(
            "the restored tab has the same number of panes and the same shape",
            ok && leaves.len() == orig.len()
                && format!("{:?}", shape(&app.tabs[before].root)) == format!("{:?}", shape(&app.tabs[split_tab].root)),
        );
        let last = app.tabs.len() - 1;
        app.close_tab(last);
        let first_split = app.tabs[split_tab].root.clone();
        let mut ids = Vec::new();
        first_split.leaves(&mut ids);
        if let Some(extra) = ids.get(1) {
            app.close_pane(*extra);
        }
        // Select only the disposable copies. A split created during the
        // confirmation must invalidate the request rather than kill a new job.
        let selected = app.tabs[n0].id;
        let survivor = app.tabs[0].focus;
        app.marked = app.tabs[n0..].iter().map(|t| t.id).collect();
        app.run_cmd(Cmd::CloseSelected(selected));
        let Overlay::Confirm { yes: stale, .. } = std::mem::replace(&mut app.overlay, Overlay::None) else {
            return Err("missing batch confirmation".into());
        };
        app.active = n0;
        app.run_action(Action::SplitPane { direction: SplitDirection::Down, profile: None });
        let count = app.panes.len();
        app.run_cmd(stale);
        r.check("batch close refuses a changed split", app.panes.len() == count && app.tabs.len() == n0 * 2);
        app.active = 0;
        app.marked = app.tabs[n0..].iter().map(|t| t.id).collect();
        let retired = app.tabs[n0].focus;
        app.run_cmd(Cmd::CloseSelected(selected));
        if let Overlay::Confirm { yes, .. } = std::mem::replace(&mut app.overlay, Overlay::None) {
            app.run_cmd(yes);
        }
        app.on_pane_exit(retired, u32::MAX);
        r.check(
            "late -1 after batch close leaves only original sessions",
            app.tabs.len() == n0
                && app.tabs[app.active].focus == survivor
                && app.panes[&survivor].exited.is_none()
                && !app.panes.contains_key(&retired)
                && app.session().tabs.len() == n0,
        );
        app.toast = None;
        // put things back as they were for the checks below
        while app.tabs.len() > n0 {
            let last = app.tabs.len() - 1;
            app.close_tab(last);
        }
        app.active = 0;
    }

    // --- background image: a 64x64 BMP gradient (red on the left -> blue on the right)
    {
        let path = std::env::temp_dir().join("wt-rs-selftest-bg.bmp");
        let (w, h) = (64usize, 64usize);
        let mut bmp: Vec<u8> = Vec::new();
        let row = (w * 3).div_ceil(4) * 4;
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&((54 + row * h) as u32).to_le_bytes());
        bmp.extend_from_slice(&[0, 0, 0, 0]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(w as i32).to_le_bytes());
        bmp.extend_from_slice(&(h as i32).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0u8; 24]);
        for _y in 0..h {
            for x in 0..w {
                let k = (x * 255 / (w - 1)) as u8;
                bmp.extend_from_slice(&[k, 0, 255 - k]); // B, G, R
            }
            bmp.resize(bmp.len() + (row - w * 3), 0);
        }
        std::fs::write(&path, &bmp).map_err(|e| e.to_string())?;
        let focus = app.tabs[app.active].focus;
        let p = path.to_string_lossy().to_string();
        if let Some(pane) = app.panes.get_mut(&focus) {
            pane.eff.profile.background_image = Some(p.clone());
            pane.eff.profile.background_image_opacity = Some(1.0);
        }
        let png = format!("{}.bgimage.png", out.trim_end_matches(".png"));
        render_png(&app, 1100, 640, &png)?;
        r.lines.push(format!("     wrote {png}"));
        r.check("background image renders without error", std::path::Path::new(&png).exists());
        // a missing file must be ignored, not crash
        if let Some(pane) = app.panes.get_mut(&focus) {
            pane.eff.profile.background_image = Some(r"C:\definitely\missing\nothing.png".into());
        }
        render_png(&app, 1100, 640, &format!("{}.bgmissing.png", out.trim_end_matches(".png")))?;
        r.check("a missing background image is ignored", true);
        let _ = std::fs::remove_file(&path);
    }

    // --- the Fluent flyouts: the new-tab dropdown and the tab context menu
    {
        app.run_action(Action::SplitPane { direction: SplitDirection::Right, profile: cmd_profile.clone() });
        let saved_height = app.height;
        app.height = app.height.max((app.settings.profiles.len() + 9) as f32 * 36.);
        app.open_profile_menu();
        let ok =
            matches!(&app.overlay, crate::app::Overlay::Menu { items, .. } if items.len() >= 5 && items.iter().any(|i| i.is_separator()));
        r.check("the dropdown opens as a flyout menu with a separator", ok);
        let layout = app.menu_layout();
        r.check(
            "flyout stays inside the window",
            layout.as_ref().is_some_and(|l| l.panel.x >= 0.0 && l.panel.x + l.panel.w <= app.width && l.panel.y + l.panel.h <= app.height),
        );
        if let Some(l) = &layout {
            // hover selects, clicking a row runs it
            let row = l.rows[1];
            r.check("hit test finds the row under the pointer", app.menu_item_at(row.x + 20.0, row.y + row.h / 2.0) == Some(1));
        }
        let hints: Vec<String> = match &app.overlay {
            crate::app::Overlay::Menu { items, .. } => items.iter().map(|i| i.hint.clone()).collect(),
            _ => vec![],
        };
        r.check("the dropdown offers an explicit update check",matches!(&app.overlay,crate::app::Overlay::Menu{items,..} if items.iter().any(|i| matches!(i.cmd,Some(crate::app::Cmd::CheckUpdates)))));
        r.check("profile rows show their ctrl+shift+n shortcut", hints.first().is_some_and(|h| h == "Ctrl+Shift+1"));
        r.lines.push(format!("     hints: {:?}", hints));
        let png = format!("{}.dropdown.png", out.trim_end_matches(".png"));
        render_png(&app, 1100, 640, &png)?;
        r.lines.push(format!("     wrote {png}"));
        let old_height = saved_height;
        app.height = 220.;
        app.fit_profile_menu();
        r.check(
            "short window has searchable profiles",
            matches!(&app.overlay,Overlay::List{items,..} if items.iter().any(|(_,cmd)|matches!(cmd,Cmd::DetectShells)))
                && app.overlay_rect().is_some_and(|r| r.y + r.h <= app.height),
        );
        app.height = old_height;
        // keyboard: Down skips the separator and wraps
        let n_before = app.tabs.len();
        app.overlay = crate::app::Overlay::None;
        let tab_rect = app.tab_layout().tabs[0];
        app.open_tab_menu(0, tab_rect);
        render_png(&app, 1100, 640, &format!("{}.tabmenu.png", out.trim_end_matches(".png")))?;
        r.check("the tab context menu opens", matches!(app.overlay, crate::app::Overlay::Menu { .. }));
        app.overlay = crate::app::Overlay::None;
        r.check("closing the menu changed nothing", app.tabs.len() == n_before);
    }

    // --- the settings tab (config redirected to a temp dir: the real settings.json is never touched)
    {
        use crate::settings_page::Page;
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let dir = std::env::temp_dir().join(format!("wt-rs-selftest-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("wt-rs"));
        #[allow(unused_unsafe)]
        unsafe {
            std::env::set_var("APPDATA", &dir);
        }
        let click = |app: &mut App, rect: crate::render::Rect| {
            let (x, y) = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
            app.on_mouse_move(x, y);
            app.on_mouse_down(MouseButton::Left, x, y);
            app.on_mouse_up(MouseButton::Left, x, y);
        };
        let button = app.layout_button();
        let before = app.tabs[app.active].focus;
        let old_animation = app.settings.animations;
        app.settings.animations = false;
        click(&mut app, button);
        r.check("layout opens directly from the caption", matches!(app.overlay, Overlay::Layout { .. }));
        render_png(&app, 1100, 640, &format!("{}.layout.png", out.trim_end_matches(".png")))?;
        app.on_key_down(VK_ESCAPE.0);
        r.check("Escape cancels layout", matches!(app.overlay, Overlay::None) && app.tab_edge() == "top");
        app.settings.animations = old_animation;
        for (i, edge) in [(1, "left"), (2, "right"), (3, "bottom"), (0, "top")] {
            click(&mut app, button);
            let tile = app.layout_items()[i];
            click(&mut app, tile);
            r.check(
                &format!("caption moves tabs to {edge} and retains focus"),
                app.tab_edge() == edge
                    && app.tabs[app.active].focus == before
                    && app.layout_button().x == button.x
                    && matches!(app.overlay, Overlay::None),
            );
            r.check(&format!("{edge} layout saved"), Settings::load().0.tab_position == edge);
            if app.vertical_tabs() {
                let sign = if edge == "left" { 1. } else { -1. };
                let old = app.rail_width();
                let g = app.rail_grip().unwrap();
                let (x, y) = (g.x + g.w / 2., g.y + g.h / 2.);
                let target = if edge == "left" { 458. } else { 134. };
                let end = x + (target - old) * sign;
                app.on_mouse_move(x, y);
                r.check(&format!("{edge} resize grip wins hit test"), app.hit_test(x, y) == Hit::RailGrip && app.cursor_kind == 3);
                app.on_mouse_down(MouseButton::Left, x, y);
                app.on_mouse_move(end, y);
                r.check(
                    &format!("{edge} resize previews without saving"),
                    app.rail_width() == target
                        && app.content_rect().w == app.width - target
                        && Settings::load().0.sidebar_width == old as u32,
                );
                app.on_mouse_up(MouseButton::Left, end, y);
                r.check(
                    &format!("{edge} resize saved on release"),
                    Settings::load().0.sidebar_width == target as u32 && app.tabs[app.active].focus == before,
                );
                let grip = app.rail_grip().unwrap();
                app.on_mouse_down(MouseButton::Left, grip.x + 2., y);
                app.on_mouse_move(end + sign * 5000., y);
                r.check(&format!("{edge} wide rail leaves usable terminal"), app.content_rect().w >= 160.);
                app.on_mouse_move(end - sign * 5000., y);
                r.check(&format!("{edge} narrow rail retains controls"), app.rail_width() == 96.);
                app.on_key_down(VK_ESCAPE.0);
                app.on_mouse_up(MouseButton::Left, end, y);
                r.check(&format!("{edge} Escape restores width"), app.rail_width() == target && app.rail_drag.is_none());
            } else {
                r.check(&format!("{edge} horizontal has no side grip"), app.rail_grip().is_none());
            }
        }
        app.run_action(Action::TabPosition);
        app.on_key_down(VK_RIGHT.0);
        app.on_key_down(VK_RETURN.0);
        app.on_char(13, false);
        r.check("keyboard layout selection", app.tab_edge() == "left");
        click(&mut app, button);
        let toggle = app.layout_items()[4];
        click(&mut app, toggle);
        r.check("quick toggle stays open", !app.settings.always_show_tabs && matches!(app.overlay, Overlay::Layout { .. }));
        click(&mut app, toggle);
        let top = app.layout_items()[0];
        click(&mut app, top);
        click(&mut app, button);
        let more = app.layout_items()[5];
        click(&mut app, more);
        r.check("quick link opens Appearance", app.active_is_settings() && app.settings_ui.page == Page::Appearance);
        app.close_tab(app.active);
        let w = app.width;
        app.width = 360.;
        let narrow = app.tab_layout();
        r.check(
            "compact layout control clears tab and window buttons",
            narrow.dropdown.x + narrow.dropdown.w <= app.groups_button().x
                && app.layout_button().x + app.layout_button().w <= narrow.min.x
                && app.layout_panel().x >= 0.,
        );
        app.width = w;
        let active = app.active;
        app.switch_tab(0);
        let tab = app.tab_layout().tabs[0];
        app.on_wheel(-30, tab.x + 10., tab.y + 10.);
        r.check("fractional wheel ticks do not skip tabs", app.active == 0);
        app.on_wheel(-90, tab.x + 10., tab.y + 10.);
        r.check("wheel ticks accumulate to one tab", app.active == 1);
        app.switch_tab(active);
        let none = crate::input::Mods { shift: false, ctrl: false, alt: false };
        let tabs_before = app.tabs.len();
        app.open_settings_tab();
        r.check("Ctrl+, opens a real tab for the settings", app.tabs.len() == tabs_before + 1 && app.active_is_settings());
        app.open_settings_tab();
        r.check("opening it again switches to it instead of adding another", app.tabs.len() == tabs_before + 1);
        r.check("the settings tab is titled Settings", app.tab_title(app.active) == "Settings");
        r.check("a settings tab has no panes (so no stray hit areas)", app.rects.is_empty());
        let base = out.trim_end_matches(".png").to_string();
        for (name, page) in [
            ("startup", Page::Startup),
            ("interaction", Page::Interaction),
            ("appearance", Page::Appearance),
            ("schemes", Page::Schemes),
            ("rendering", Page::Rendering),
            ("profile", Page::Profile(0)),
        ] {
            app.settings_ui.page = page;
            app.settings_ui.scroll = 0.0;
            render_png(&app, 1100, 700, &format!("{base}.page-{name}.png"))?;
        }
        r.lines.push(format!("     wrote {base}.page-*.png"));

        // clicking a navigation entry switches the page
        app.settings_ui.page = Page::Startup;
        let geo = app.settings_geo();
        let (_, nav_r) = geo.nav_items[1];
        app.settings_mouse_down(nav_r.x + 20.0, nav_r.y + nav_r.h / 2.0);
        r.check("clicking the sidebar changes page", app.settings_ui.page == Page::Interaction);

        // keyboard: Tab to the first switch, Space flips it, and it lands in settings.json
        let was = app.settings.copy_on_select;
        r.check("Tab moves focus to the first control", app.settings_key(VK_TAB.0, none));
        r.check("Space on a switch handles the key", app.settings_key(VK_SPACE.0, none));
        r.check("the switch is persisted and applied", app.settings.copy_on_select != was);
        let file = std::fs::read_to_string(dir.join("wt-rs").join("settings.json")).unwrap_or_default();
        r.check("settings.json now holds the new value", file.contains("copyOnSelect"));

        // a stepper: Right nudges it
        app.settings_ui.page = Page::Appearance;
        let rows = app.page_rows(Page::Appearance);
        let pad_i = rows.iter().position(|r| r.key == "padding").unwrap_or(0);
        let pad_before = app.settings.padding;
        app.settings_ui.focus = pad_i;
        app.settings_key(VK_RIGHT.0, none);
        r.check("Right steps the padding up", app.settings.padding > pad_before);

        // a slider by mouse
        let rows = app.page_rows(Page::Appearance);
        let op_i = rows.iter().position(|r| r.key == "windowOpacity").unwrap_or(0);
        app.settings_ui.scroll = 0.0;
        let geo = app.settings_geo();
        let g = &geo.rows[op_i];
        app.settings_mouse_down(g.track.x + g.track.w * 0.5, g.track.y + g.track.h / 2.0);
        app.settings_mouse_up();
        r.check("dragging the opacity slider changes the opacity", app.settings.window_opacity < 100);
        app.settings_ui.focus = op_i;
        for _ in 0..40 {
            app.settings_key(VK_RIGHT.0, none);
        }
        r.check("slider keys clamp at 100%", app.settings.window_opacity == 100);

        // a dropdown opens the flyout
        let theme_i = app.page_rows(Page::Appearance).iter().position(|r| r.key == "theme").unwrap_or(0);
        app.settings_ui.focus = theme_i;
        app.settings_key(VK_RETURN.0, none);
        r.check(
            "a dropdown opens a flyout of its options",
            matches!(&app.overlay, crate::app::Overlay::Menu { items, .. } if items.len() == 3),
        );
        app.overlay = crate::app::Overlay::None;

        // text editing on a profile page
        app.settings_ui.page = Page::Profile(0);
        app.settings_ui.focus = 0;
        let old_name = app.settings.profiles[0].name.clone();
        app.settings_key(VK_RETURN.0, none); // activates "Name"
        r.check("Enter starts editing a text field", app.settings_ui.edit.is_some());
        for _ in 0..old_name.chars().count() {
            app.settings_key(VK_BACK.0, none);
        }
        for c in "Renamed".chars() {
            app.settings_char(c);
        }
        app.settings_key(VK_RETURN.0, none);
        r.check("the edited profile name is saved and applied", app.settings.profiles.iter().any(|p| p.name == "Renamed"));
        let file = std::fs::read_to_string(dir.join("wt-rs").join("settings.json")).unwrap_or_default();
        r.check("settings.json keeps its header comment after profile edits", file.starts_with("// wt-rs settings"));

        // a colour scheme card
        app.settings_ui.page = Page::Schemes;
        app.settings_ui.scroll = 0.0;
        let geo = app.settings_geo();
        let (idx, cr) = geo.schemes.iter().find(|(i, _)| app.settings.schemes[*i].name == "Dracula").cloned().unwrap();
        let _ = idx;
        app.settings_mouse_down(cr.x + 10.0, cr.y + 10.0);
        r.check("clicking a scheme card makes it the default", app.settings.color_scheme == "Dracula");

        // shortcuts: rebind New tab, then reset
        app.settings_ui.page = Page::Shortcuts;
        app.settings_ui.scroll = 0.0;
        render_png(&app, 1100, 700, &format!("{base}.page-shortcuts.png"))?;
        let t_chord = wt_config::KeyChord::new("t", true, true, false);
        let j_chord = wt_config::KeyChord::new("j", true, true, false);
        let rows = app.page_rows(Page::Shortcuts);
        let new_tab_row = rows.iter().position(|r| matches!(&r.ctl, crate::settings_page::Ctl::Shortcut { chord, command, .. } if chord == "ctrl+shift+t" && command == "\"newTab\"")).unwrap_or(0);
        app.settings_ui.focus = new_tab_row;
        app.settings_key(VK_RETURN.0, none);
        r.check("Enter on a shortcut waits for the new keys", app.settings_ui.capture == Some(new_tab_row));
        app.settings_key(b'J' as u16, crate::input::Mods { shift: true, ctrl: true, alt: false });
        r.check("the new chord opens a new tab", matches!(app.bindings.get(&j_chord), Some(wt_config::Action::NewTab { .. })));
        r.check("the old chord is released", !app.bindings.contains_key(&t_chord));
        let file = std::fs::read_to_string(dir.join("wt-rs").join("settings.json")).unwrap_or_default();
        r.check("the rebinding is stored in settings.json", file.contains("ctrl+shift+j") && file.contains("unbound"));
        let rows = app.page_rows(Page::Shortcuts);
        let again = rows.iter().position(|r| matches!(&r.ctl, crate::settings_page::Ctl::Shortcut { chord, command, .. } if chord == "ctrl+shift+j" && command == "\"newTab\"")).unwrap_or(0);
        app.settings_ui.focus = again;
        app.settings_key(VK_RETURN.0, none);
        app.settings_key(VK_ESCAPE.0, none);
        r.check("Esc cancels a shortcut change", app.settings_ui.capture.is_none() && app.bindings.contains_key(&j_chord));
        app.settings_key(VK_RETURN.0, none);
        app.settings_key(VK_DELETE.0, none);
        r.check("Delete unbinds a shortcut", !app.bindings.contains_key(&j_chord));
        app.run_cmd(crate::app::Cmd::ResetShortcuts);
        r.check(
            "Reset brings the defaults back",
            matches!(app.bindings.get(&t_chord), Some(wt_config::Action::NewTab { .. })) && !app.bindings.contains_key(&j_chord),
        );

        // profiles: add, duplicate, delete (twice to confirm), hide a detected one
        let n0 = app.settings.profiles.len();
        app.run_cmd(crate::app::Cmd::AddProfile);
        r.check(
            "Add a new profile appends one and opens it",
            app.settings.profiles.len() == n0 + 1
                && matches!(app.settings_ui.page, Page::Profile(i) if app.settings.profiles[i].name == "New profile"),
        );
        let new_guid = app.settings.profiles.iter().find(|p| p.name == "New profile").map(|p| p.guid.clone()).unwrap_or_default();
        app.run_cmd(crate::app::Cmd::DuplicateProfile(new_guid.clone()));
        r.check("Duplicate makes a copy", app.settings.profiles.iter().any(|p| p.name == "New profile (copy)"));
        app.run_cmd(crate::app::Cmd::DeleteProfile(new_guid.clone()));
        r.check("the first Delete press only asks for confirmation", app.settings.profiles.iter().any(|p| p.guid == new_guid));
        app.run_cmd(crate::app::Cmd::DeleteProfile(new_guid.clone()));
        r.check("the second Delete press removes the profile", !app.settings.profiles.iter().any(|p| p.guid == new_guid));
        let cmd_guid = app.settings.profiles.iter().find(|p| p.name == "Command Prompt").map(|p| p.guid.clone()).unwrap_or_default();
        app.run_cmd(crate::app::Cmd::DeleteProfile(cmd_guid.clone()));
        app.run_cmd(crate::app::Cmd::DeleteProfile(cmd_guid.clone()));
        r.check("deleting a detected profile hides it", app.settings.profiles.iter().any(|p| p.guid == cmd_guid && p.hidden));

        // colour scheme editor
        let n_schemes = app.settings.schemes.len();
        app.settings_ui.page = Page::Schemes;
        app.settings_ui.scroll = 1.0e6;
        app.settings_wheel(0, 700.0); // clamps to the end of the page
        let geo = app.settings_geo();
        let (_, new_card) = *geo.schemes.last().unwrap();
        app.settings_mouse_down(new_card.x + 10.0, new_card.y + 10.0);
        r.check(
            "the new-scheme card duplicates the default and opens the editor",
            app.settings.schemes.len() == n_schemes + 1
                && matches!(app.settings_ui.page, Page::SchemeEdit(i) if app.settings.schemes[i].name.ends_with(" copy")),
        );
        let Page::SchemeEdit(si) = app.settings_ui.page else { return Err("no scheme editor".into()) };
        let name = app.settings.schemes[si].name.clone();
        render_png(&app, 1100, 700, &format!("{base}.page-schemeedit.png"))?;
        let edit_row = |app: &App, key: &str| app.page_rows(app.settings_ui.page).iter().position(|r| r.key == key).unwrap_or(0);
        let type_into = |app: &mut App, row: usize, old_len: usize, text: &str| {
            app.settings_ui.focus = row;
            app.settings_key(VK_RETURN.0, none);
            for _ in 0..old_len {
                app.settings_key(VK_BACK.0, none);
            }
            for c in text.chars() {
                app.settings_char(c);
            }
            app.settings_key(VK_RETURN.0, none);
        };
        let fg_row = edit_row(&app, "foreground");
        let old = app.settings.schemes[si].foreground.len();
        type_into(&mut app, fg_row, old, "#112233");
        r.check("a valid colour is saved", app.settings.schemes[si].foreground.eq_ignore_ascii_case("#112233"));
        type_into(&mut app, fg_row, 7, "banana");
        r.check("an invalid colour is refused", app.settings.schemes[si].foreground.eq_ignore_ascii_case("#112233"));
        let cur_row = edit_row(&app, "cursorColor");
        let old_cur = app.settings.schemes[si].cursor_color.as_deref().map_or(0, str::len);
        type_into(&mut app, cur_row, old_cur, "#ABCDEF");
        r.check(
            &format!(
                "an optional colour can be set ({:?}, focus {cur_row}, edit {:?})",
                app.settings.schemes[si].cursor_color, app.settings_ui.edit
            ),
            app.settings.schemes[si].cursor_color.as_deref().is_some_and(|c| c.eq_ignore_ascii_case("#ABCDEF")),
        );
        type_into(&mut app, cur_row, 7, "");
        r.check("and cleared again", app.settings.schemes[si].cursor_color.is_none());
        let file = std::fs::read_to_string(dir.join("wt-rs").join("settings.json")).unwrap_or_default();
        r.check("the new scheme is in settings.json", file.contains(&name));
        app.run_cmd(crate::app::Cmd::SchemeAction { op: "remove".into(), name: name.clone() });
        r.check(
            "deleting a scheme you made removes it",
            !app.settings.schemes.iter().any(|c| c.name == name) && app.settings_ui.page == Page::Schemes,
        );
        // editing a built-in writes an override; Reset drops it
        let di = app.settings.schemes.iter().position(|c| c.name == "Dracula").unwrap();
        app.settings_ui.page = Page::SchemeEdit(di);
        let bg_row = edit_row(&app, "background");
        let old_bg = app.settings.schemes[di].background.clone();
        type_into(&mut app, bg_row, old_bg.len(), "#010203");
        r.check(
            "editing a built-in scheme overrides it",
            app.settings.schemes.iter().any(|c| c.name == "Dracula" && c.background.eq_ignore_ascii_case("#010203")),
        );
        app.run_cmd(crate::app::Cmd::SchemeAction { op: "remove".into(), name: "Dracula".into() });
        r.check(
            "Reset brings the built-in colours back",
            app.settings.schemes.iter().any(|c| c.name == "Dracula" && c.background.eq_ignore_ascii_case(&old_bg)),
        );

        // close the settings tab again
        let i = app.tabs.iter().position(|t| t.kind == crate::app::TabKind::Settings).unwrap();
        app.close_tab(i);
        r.check("the settings tab closes cleanly", app.tabs.len() == tabs_before && !app.active_is_settings());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- tab bar options: tabs in their own row, and hiding the bar for a single tab
    {
        let base = out.trim_end_matches(".png").to_string();
        app.active = 0;
        let cap = app.caption_h();
        app.settings.show_tabs_in_titlebar = false;
        app.relayout();
        let l = app.tab_layout();
        r.check("a separate tab row adds height under the caption row", app.titlebar_h() > cap && l.tabs[0].y >= cap);
        let c = l.tabs[0];
        let hit = app.hit_test(c.x + c.w / 2.0, c.y + c.h / 2.0);
        r.check(
            &format!(
                "tabs in their own row still respond to the mouse ({hit:?} at {:.0},{:.0} cap {cap} h {})",
                c.x + c.w / 2.0,
                c.y + c.h / 2.0,
                app.titlebar_h()
            ),
            matches!(hit, crate::app::Hit::Tab(0)),
        );
        r.check("the caption buttons stay in the top row", app.tab_layout().close.y == 0.0 && app.tab_layout().close.h == cap);
        render_png(&app, 1100, 700, &format!("{base}.tabrow.png"))?;
        app.settings.show_tabs_in_titlebar = true;
        app.settings.always_show_tabs = false;
        app.relayout();
        r.check("several tabs keep the bar even when it may be hidden", !app.tabs_hidden());
        while app.tabs.len() > 1 {
            let last = app.tabs.len() - 1;
            app.close_tab(last);
        }
        let tab0 = app.tab_layout().tabs[0];
        r.check("a single tab hides the bar", app.tabs_hidden() && (app.titlebar_h() - cap).abs() < 0.5);
        r.check(
            "the hidden bar is just a caption (drag area)",
            matches!(app.hit_test(tab0.x + tab0.w / 2.0, tab0.y + tab0.h / 2.0), crate::app::Hit::Caption),
        );
        let b = app.layout_button();
        r.check("layout control remains accessible with hidden tabs", app.hit_test(b.x + b.w / 2., b.y + b.h / 2.) == Hit::Layout);
        render_png(&app, 1100, 700, &format!("{base}.nobar.png"))?;
        app.settings.always_show_tabs = true;
        app.relayout();
    }

    // --- profile icons
    {
        let bmp = std::env::temp_dir().join(format!("wt-rs-selftest-icon-{}.bmp", std::process::id()));
        {
            // a 4x4 24-bit bitmap
            let mut f: Vec<u8> = b"BM".to_vec();
            let px = 4 * 4 * 3;
            f.extend_from_slice(&((54 + px) as u32).to_le_bytes());
            f.extend_from_slice(&[0; 4]);
            f.extend_from_slice(&54u32.to_le_bytes());
            f.extend_from_slice(&40u32.to_le_bytes());
            f.extend_from_slice(&4i32.to_le_bytes());
            f.extend_from_slice(&4i32.to_le_bytes());
            f.extend_from_slice(&1u16.to_le_bytes());
            f.extend_from_slice(&24u16.to_le_bytes());
            f.extend_from_slice(&[0; 24]);
            f.extend(std::iter::repeat_n(0x80u8, px));
            let _ = std::fs::write(&bmp, f);
        }
        let mut p = app.settings.profiles[0].clone();
        p.icon = Some(bmp.display().to_string());
        let hue = wt_term::Rgb(10, 20, 30);
        r.check(
            "an image path becomes a picture icon",
            bmp.is_file() && matches!(crate::menu::profile_icon(&p, hue), crate::menu::MenuIcon::Image(_)),
        );
        p.icon = Some("🐧".into());
        r.check(
            "an emoji becomes a tile in the profile colour",
            matches!(crate::menu::profile_icon(&p, hue), crate::menu::MenuIcon::Tile(c, ref t) if c == hue && t == "🐧"),
        );
        p.icon = Some(r"C:\no\such\picture.png".into());
        r.check(
            "a missing picture falls back to the built-in tile",
            matches!(crate::menu::profile_icon(&p, hue), crate::menu::MenuIcon::Tile(..)),
        );
        let _ = std::fs::remove_file(&bmp);
        p.icon = None;
        r.check("no icon keeps the built-in tile", matches!(crate::menu::profile_icon(&p, hue), crate::menu::MenuIcon::Tile(..)));
    }

    // --- sixel pictures
    {
        app.active = 0;
        let id = app.tabs[0].focus;
        // a solid red 48x30 picture at the cursor
        let (row_before, col_before) = {
            let p = &app.panes[&id];
            let t = p.term.lock().unwrap();
            (t.cy, t.cx)
        };
        {
            let p = &app.panes[&id];
            p.term.lock().unwrap().advance(b"\x1bPq#1;2;100;0;0#1!48~-!48~-!48~-!48~-!48~\x1b\\");
        }
        app.relayout();
        let (cw, ch) = app.cell_size();
        let p_x = |app: &App, id| {
            let p = &app.panes[&id];
            p.rect.x + app.pane_pad(p)
        };
        let p_y = |app: &App, id| {
            let p = &app.panes[&id];
            p.rect.y + app.pane_pad(p)
        };
        let (px, py) = {
            let p = &app.panes[&id];
            (p.rect.x + app.pane_pad(p) + col_before as f32 * cw, p.rect.y + app.pane_pad(p) + row_before as f32 * ch)
        };
        let n = app.panes[&id].term.lock().unwrap().images.len();
        r.check("a sixel picture is stored with the pane", n >= 1);
        let (w, h) = (1100u32, 700u32);
        let buf = render_pixels(&app, w, h)?;
        let at = |x: f32, y: f32| {
            let o = ((y as u32 * w + x as u32) * 4) as usize;
            (buf[o + 2], buf[o + 1], buf[o]) // r, g, b
        };
        let (rr, gg, bb) = at(px + 24.0, py + 15.0);
        r.check(&format!("the picture is drawn in red at its cell ({rr},{gg},{bb})"), rr > 200 && gg < 40 && bb < 40);
        let (rr2, gg2, _) = at(px + 60.0 + cw, py + 15.0);
        r.check("and not beyond its right edge", !(rr2 > 200 && gg2 < 40));
        render_png(&app, 1100, 700, &format!("{}.sixel.png", out.trim_end_matches(".png")))?;
        // kitty graphics: a 1x1 green RGB pixel stretched over 3x2 cells
        app.panes[&id].term.lock().unwrap().advance(b"\x1b[2J\x1b[H\x1b_Ga=T,f=24,s=1,v=1,i=1,c=3,r=2,q=2;AP8A\x1b\\");
        let (kx, ky) = (p_x(&app, id), p_y(&app, id));
        let buf = render_pixels(&app, w, h)?;
        let o = (((ky + ch * 0.5) as u32 * w + (kx + cw * 1.5) as u32) * 4) as usize;
        r.check(
            &format!("a kitty picture is stretched over its cells ({},{},{})", buf[o + 2], buf[o + 1], buf[o]),
            buf[o + 1] > 200 && buf[o + 2] < 40,
        );
        // and through the real console path: a program printing a sixel file
        let file = std::env::temp_dir().join(format!("wt-rs-selftest-{}.six", std::process::id()));
        let _ = std::fs::write(&file, b"\x1bPq#1;2;0;0;100#1!30~-!30~\x1b\\done-six\r\n");
        let before = app.panes[&id].term.lock().unwrap().images.len();
        app.send_input(format!("type \"{}\"\r", file.display()).as_bytes());
        let ok = wait_for(&mut app, id, "done-six", 6000);
        r.check("a program's sixel output becomes a picture", ok && app.panes[&id].term.lock().unwrap().images.len() > before);
        let _ = std::fs::remove_file(&file);
        // clean up so later checks see a normal screen
        app.panes[&id].term.lock().unwrap().advance(b"\x1b[2J\x1b[H");
    }

    // The strip menu is independent of the + dropdown, and hovering is inert.
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let before = app.tabs.len();
        app.fullscreen = false;
        app.settings.tab_position = "left".into();
        let hover = |a: &mut App, x: f32, y: f32| {
            a.open_strip_menu(x, y);
            let row = a.menu_layout().unwrap().rows[1];
            a.on_mouse_move(row.x + 30., row.y + row.h / 2.);
        };
        app.width = 1100.;
        app.height = 640.;
        app.relayout();
        hover(&mut app, 70., 600.);
        r.check(
            "profile hover opens only visible shells without launching",
            app.tabs.len() == before
                && matches!(&app.overlay,Overlay::Menu{profiles:Some(p),..}
            if p.items.iter().map(|i|&i.label).eq(app.settings.profiles.iter().filter(|p|!p.hidden).map(|p|&p.name))),
        );
        let (child, _) = app.profile_layout().ok_or("profile hover did not open")?;
        let parent = app.menu_layout().unwrap();
        r.check("profile submenu touches right of parent", (child.panel.x - parent.panel.x - parent.panel.w).abs() < 1.);
        let row = child.rows[0];
        app.on_mouse_move(parent.panel.x + parent.panel.w - 6., parent.rows[2].y + 4.);
        app.on_mouse_move(row.x + 8., row.y + 12.);
        r.check(
            "diagonal movement keeps profile submenu",
            matches!(&app.overlay,Overlay::Menu{profiles:Some(p),..} if p.selected==Some(0) && p.leave.is_none()),
        );
        render_png(&app, 1100, 640, &format!("{}.profiles.png", out.trim_end_matches(".png")))?;
        app.on_mouse_move(parent.rows[0].x + 20., parent.rows[0].y + 10.);
        // No timer tick: another action must take over immediately.
        r.check(
            "hovering another action retires submenu",
            app.profile_layout().is_none() && matches!(app.overlay, Overlay::Menu { sel: 0, .. }),
        );
        for (width, height, anchor) in [(1100., 640., 70.), (1100., 640., 1080.), (360., 220., 50.)] {
            app.width = width;
            app.height = height;
            app.open_strip_menu(anchor, height - 20.);
            let Overlay::Menu { items, .. } = &app.overlay else { return Err("missing tab bar menu".into()) };
            let actions: Vec<_> = items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| match item.cmd {
                    None | Some(Cmd::ProfilesMenu) => None,
                    Some(_) => Some(i),
                })
                .collect();
            r.check(
                "tab bar exposes Recently Closed",
                items.iter().any(|item| matches!(item.cmd, Some(Cmd::Recovery(crate::recovery::Action::Recent(false))))),
            );
            for i in actions {
                hover(&mut app, anchor, height - 20.);
                let row = app.menu_layout().unwrap().rows[i];
                let (x, y) = (row.x + row.w / 2., row.y + row.h / 2.);
                app.on_mouse_move(x, y);
                r.check(
                    &format!("immediate hover to row {i} at {width} x={anchor}"),
                    matches!(app.overlay,Overlay::Menu{profiles:None,sel,..} if sel==i) && app.tabs.len() == before,
                );
            }
        }
        app.width = 1100.;
        app.height = 640.;
        app.open_strip_menu(70., 600.);
        app.on_key_down(VK_DOWN.0);
        app.on_key_down(VK_RIGHT.0);
        r.check("right arrow enters profile list", matches!(&app.overlay,Overlay::Menu{profiles:Some(p),..} if p.selected==Some(0)));
        app.on_key_down(VK_LEFT.0);
        r.check("left arrow returns to parent", matches!(app.overlay, Overlay::Menu { profiles: None, sel: 1, .. }));
        hover(&mut app, 1080., 50.);
        let (child, _) = app.profile_layout().unwrap();
        r.check("profile submenu opens left at right edge", child.panel.x + child.panel.w <= app.menu_layout().unwrap().panel.x + 0.5);
        app.width = 360.;
        app.height = 220.;
        hover(&mut app, 50., 180.);
        if let Overlay::Menu { profiles: Some(p), .. } = &mut app.overlay {
            let sample = p.items[0].clone();
            p.items.extend(std::iter::repeat_n(sample, 20));
        }
        let (child, _) = app.profile_layout().unwrap();
        r.check(
            "compact profile submenu fits",
            child.panel.y >= 0. && child.panel.y + child.panel.h <= app.height && child.panel.x + child.panel.w <= app.width,
        );
        app.on_wheel(-120, child.rows[0].x + 16., child.rows[0].y + 14.);
        r.check("wheel scrolls profiles without launching", app.profile_layout().unwrap().1 == 1 && app.tabs.len() == before);
        app.on_key_down(VK_END.0);
        let (child, first) = app.profile_layout().unwrap();
        r.check("keyboard reaches last profile",matches!(&app.overlay,Overlay::Menu{profiles:Some(p),..} if first+child.rows.len()==p.items.len() && p.selected==Some(p.items.len()-1)));
        app.on_key_down(VK_ESCAPE.0);
        app.on_key_down(VK_ESCAPE.0);
        r.check("Escape closes both levels without launching", matches!(app.overlay, Overlay::None) && app.tabs.len() == before);
        app.width = 1100.;
        app.height = 640.;
        app.relayout();
        // The earlier settings test intentionally hid Command Prompt.
        // Use an isolated, visible profile without touching the user's list.
        app.settings.profiles.insert(
            0,
            wt_config::Profile {
                name: "Flyout test".into(),
                guid: "flyout-test".into(),
                commandline: "cmd.exe /d".into(),
                ..Default::default()
            },
        );
        hover(&mut app, 50., 300.);
        let index = 0;
        let row = app.profile_layout().unwrap().0.rows[index];
        let (x, y) = (row.x + 20., row.y + 10.);
        app.on_mouse_move(x, y);
        app.on_mouse_down(MouseButton::Left, x, y);
        app.on_mouse_up(MouseButton::Left, x, y);
        r.check(
            "one click launches one chosen profile",
            app.tabs.len() == before + 1
                && app.focus_pane().is_some_and(|p| p.eff.profile.name == "Flyout test")
                && matches!(app.overlay, Overlay::None),
        );
        if app.tabs.len() > before {
            app.close_tab(app.active);
        }
        app.settings.profiles.remove(0);
    }

    // Opt in because these profiles start real login shells and their startup scripts.
    if let Ok(shells) = std::env::var("WT_SELFTEST_SHELLS") {
        app.settings.tab_position = "left".into();
        app.fullscreen = false;
        app.width = 1100.;
        app.height = 640.;
        for (idx, name) in shells.split(';').enumerate() {
            app.height = if idx < 2 { 640. } else { 260. };
            app.relayout();
            let button = app.tab_layout().dropdown;
            app.on_mouse_down(MouseButton::Left, button.x + 10., button.y + 10.);
            app.on_mouse_up(MouseButton::Left, button.x + 10., button.y + 10.);
            let n = app.tabs.len();
            match &app.overlay {
                Overlay::Menu { items, .. } => {
                    let index = items.iter().position(|it| it.label == name).ok_or_else(|| format!("missing profile {name}"))?;
                    let row = app.menu_layout().unwrap().rows[index];
                    app.on_mouse_move(row.x + 20., row.y + 12.);
                    app.on_mouse_down(MouseButton::Left, row.x + 20., row.y + 12.);
                    app.on_mouse_up(MouseButton::Left, row.x + 20., row.y + 12.);
                }
                Overlay::List { .. } => {
                    for unit in name.encode_utf16() {
                        app.on_char(unit, false);
                    }
                    app.on_key_down(VK_RETURN_U16);
                    app.on_char(13, false);
                    r.check(&format!("compact search selects {name}"), app.tabs.len() == n + 1);
                }
                _ => return Err("missing profile dropdown".into()),
            }
            if app.tabs.len() != n + 1 {
                return Err(format!("failed to open {name}"));
            }
            let id = app.tabs[app.active].focus;
            r.check(&format!("dropdown opens {name}"), app.panes[&id].eff.profile.name == name);
            pump(&mut app, 1400);
            for number in [41, 42] {
                if !app.panes.contains_key(&id) {
                    return Err(format!("{name} exited early"));
                }
                app.send_input(format!("printf 'wt-check-%d\\n' $(({number}+100))\r").as_bytes());
                let ok = wait_for(&mut app, id, &format!("wt-check-{}", number + 100), 12000);
                r.check(&format!("{name} interactive command {number}"), ok);
                if !ok {
                    break;
                }
            }
            if app.panes.contains_key(&id) {
                app.send_input(b"exit\r");
                pump(&mut app, 500);
                if app.panes.contains_key(&id) {
                    app.close_tab(app.active);
                }
            }
        }
    }
    // --- closing everything
    drop(app);
    let n = r.checks;
    let mut s = r.lines.join("\n");
    s.push_str(&format!("\n\n{} checks, {} failed", n, r.failed));
    if r.failed > 0 {
        return Err(s);
    }
    Ok(s)
}

const VK_ESCAPE_U16: u16 = 0x1B;
const VK_BACK_U16: u16 = 0x08;
const VK_RETURN_U16: u16 = 0x0D;

// ---------------------------------------------------------------------- real window test

fn spin(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn text_of_focus() -> String {
    crate::wnd::APP
        .with(|a| {
            let g = a.borrow();
            let app = g.as_ref()?;
            let id = app.focus_pane_id()?;
            Some(screen_text(app, id))
        })
        .unwrap_or_default()
}

/// Occurrences of `needle` anywhere in the focused pane's scrollback + screen.
fn count_in_buffer(needle: &str) -> usize {
    crate::wnd::APP
        .with(|a| {
            let g = a.borrow();
            let app = g.as_ref()?;
            let p = app.focus_pane()?;
            let t = p.term.lock().unwrap();
            let (lo, hi) = t.id_range();
            let mut n = 0;
            for id in lo..hi {
                if let Some(row) = t.row_by_id(id) {
                    n += t.row_text(&row, 0, row.cells.len() - 1).matches(needle).count();
                }
            }
            Some(n)
        })
        .unwrap_or(0)
}

fn wait_text(needle: &str, ms: u64) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        spin(60);
        if text_of_focus().contains(needle) {
            return true;
        }
    }
    false
}

/// Drives the *real* window procedure through SendMessage on a window that is never shown.
/// A second hidden wt-rs process with real shells. Use the production
/// drag path, substituting only the hidden window's z-order.
pub fn drop_source(args: &[String]) -> Result<(), String> {
    use crate::wnd;
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    if args.len() != 4 {
        return Err("missing peer".into());
    }
    let target = args[1].parse::<isize>().map_err(|e| e.to_string())?;
    let mut dest = POINT { x: args[2].parse().map_err(|_| "x")?, y: args[3].parse().map_err(|_| "y")? };
    wnd::TEST_MODE.set(true);
    wnd::TEST_PEER.set(Some(target));
    let mut settings = Settings::default();
    settings.finalize();
    let cli = wnd::Cli {
        profile: Some("Command Prompt".into()),
        command: Some("cmd.exe /d /k set WT_DROP_STATE=preserved".into()),
        ..Default::default()
    };
    let h = wnd::init(cli, false, (settings, vec![])).ok_or("child init")?;
    let r = wnd::with_app_of(h, |a| {
        a.split(SplitDirection::Right, Some("Command Prompt"), Some("cmd.exe /d /k set WT_DROP_STATE=second"));
        a.tabs[0].custom_title = Some("Remote split".into());
        a.tabs[0].group = Some("Remote".into());
        a.relayout();
        for p in a.panes.values() {
            p.write(b"for /l %i in (1,1,80) do @echo row-%i\recho before-transfer\r");
        }
        a.tab_layout().tabs[0]
    })
    .unwrap();
    spin(650);
    unsafe {
        let _ = ScreenToClient(h, &mut dest);
        let at = |x: i32, y: i32| LPARAM(((y as u16 as u32) << 16 | x as u16 as u32) as isize);
        let peer = windows::Win32::Foundation::HWND(target as *mut _);
        if crate::live::offer_drop(h, peer, at(-30000, -30000)).is_ok() || wnd::with_app_of(h, |a| a.panes.len()) != Some(2) {
            return Err("invalid drop removed source panes".into());
        }
        let start = at(r.x as i32 + 12, r.y as i32 + 12);
        SendMessageW(h, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(start));
        SendMessageW(h, WM_MOUSEMOVE, Some(WPARAM(1)), Some(at(40, 240)));
        SendMessageW(h, WM_LBUTTONUP, Some(WPARAM(0)), Some(at(dest.x, dest.y)));
        if IsWindow(Some(h)).as_bool() {
            return Err("source retained its window".into());
        }
    }
    crate::live::finish_drops();
    Ok(())
}

pub fn run_window() -> Result<String, String> {
    use windows::Win32::Foundation::{LPARAM, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;

    crate::wnd::TEST_MODE.with(|t| t.set(true));
    let mut r = Report { lines: vec![], checks: 0, failed: 0 };
    let mut settings = Settings::default();
    settings.finalize();
    let cli = crate::wnd::Cli { profile: Some("Command Prompt".into()), cols: Some(100), rows: Some(28), ..Default::default() };
    let hwnd = crate::wnd::init(cli, false, (settings, vec![])).ok_or("init failed")?;
    unsafe {
        r.check("window exists but is not visible", !IsWindowVisible(hwnd).as_bool());
    }
    spin(500);

    let send = |msg: u32, wp: usize, lp: isize| -> isize { unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 } };
    let mk = |x: i32, y: i32| -> isize { ((y as u16 as u32) << 16 | (x as u16 as u32)) as isize };

    // DWM accepts the system backdrop on this (never shown) window and reports it back.
    unsafe {
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
        let want: i32 = 2; // DWMSBT_MAINWINDOW = Mica
        let set = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(38), &want as *const _ as *const std::ffi::c_void, 4);
        let mut got: i32 = 0;
        let get = DwmGetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(38), &mut got as *mut _ as *mut std::ffi::c_void, 4);
        r.check(&format!("DWM accepts the Mica backdrop and reads it back ({got})"), set.is_ok() && get.is_ok() && got == 2);
        let none: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(38), &none as *const _ as *const std::ffi::c_void, 4);
    }

    // Paint through the real HWND render target.
    send(WM_PAINT, 0, 0);
    let painted = crate::wnd::APP.with(|a| a.borrow().as_ref().is_some_and(|x| x.target.is_some()));
    r.check("HWND render target created and painted", painted);

    // Dispatch the first wake without painting, then simulate a continuous
    // producer. It must not get to refill the queue ahead of user input.
    let notify = crate::wnd::APP.with(|a| a.borrow().as_ref().unwrap().focus_pane().unwrap().notify.clone());
    let pop_wake = || unsafe {
        let mut msg = MSG::default();
        if PeekMessageW(&mut msg, Some(hwnd), WM_APP_WAKE, WM_APP_WAKE, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
            true
        } else {
            false
        }
    };
    notify.wake();
    let first = pop_wake();
    for _ in 0..10000 {
        notify.wake();
    }
    r.check("10k output notifications leave input ahead of the next frame", first && !pop_wake());
    send(WM_PAINT, 0, 0);
    notify.wake();
    r.check("paint rearms output", pop_wake());
    spin(120);
    r.check("hidden window drains output without a paint", !notify.pending.load(std::sync::atomic::Ordering::Acquire));

    crate::wnd::APP.with(|a| {
        let mut g = a.borrow_mut();
        let app = g.as_mut().unwrap();
        let rects = std::mem::take(&mut app.rects);
        let term = app.focus_pane().unwrap().term.clone();
        term.lock().unwrap().advance(b"background");
        notify.pending.store(true, std::sync::atomic::Ordering::Release);
        r.check("background output skips full redraw", !app.visible_output() && !app.flush_output());
        term.lock().unwrap().progress = (wt_term::ProgressState::Indeterminate, 0);
        notify.pending.store(true, std::sync::atomic::Ordering::Release);
        r.check("background progress changes repaint the tab", app.flush_output());
        term.lock().unwrap().progress = (wt_term::ProgressState::None, 0);
        app.rects = rects;
        notify.pending.store(true, std::sync::atomic::Ordering::Release);
        r.check("visible output requests a frame", app.visible_output() && app.flush_output());
    });

    crate::wnd::APP.with(|a| {
        use crate::wnd::TEST_INVALIDATIONS;
        let mut g = a.borrow_mut();
        let app = g.as_mut().unwrap();
        let rect = app.focus_pane().unwrap().rect;
        let x = rect.x + rect.w * 0.5;
        let y = rect.y + rect.h * 0.5;
        app.on_mouse_move(x, y);
        TEST_INVALIDATIONS.set(0);
        for i in 0..1000 {
            app.on_mouse_move(x + (i % 30) as f32, y);
        }
        r.check("1000 plain mouse moves leave the window clean", TEST_INVALIDATIONS.get() == 0);
        app.focus_pane_mut().unwrap().hover = Some(wt_term::Match { row: 0, start: 0, end: 2 });
        app.ctrl_down = false;
        app.update_hover_url();
        r.check("leaving a link invalidates the underline", TEST_INVALIDATIONS.get() == 1 && app.focus_pane().unwrap().hover.is_none());
    });

    // A running kitty animation advances on the live window's clock while its timer runs.
    {
        let seen = crate::wnd::APP.with(|a| {
            let mut g = a.borrow_mut();
            let app = g.as_mut()?;
            let id = app.tabs[app.active].focus;
            let term = app.panes.get(&id)?.term.clone();
            term.lock().unwrap().advance(
                b"\x1b_Ga=T,f=24,s=1,v=1,i=21,q=2;/wAA\x1b\\\x1b_Ga=f,i=21,f=24,s=1,v=1,z=40,q=2;AP8A\x1b\\\x1b_Ga=a,i=21,s=3,q=2\x1b\\",
            );
            Some(term)
        });
        let mut ids = std::collections::HashSet::new();
        let mut animating = false;
        if let Some(term) = seen {
            for _ in 0..12 {
                spin(40);
                let t = term.lock().unwrap();
                animating |= t.animating();
                if let Some(p) = t.images.first() {
                    ids.insert(t.frame_image(p).id);
                }
            }
        }
        r.check(&format!("a kitty animation cycles through its frames over time ({} distinct)", ids.len()), animating && ids.len() >= 2);
    }

    // Frame geometry: client area must extend to the very top (custom title bar).
    unsafe {
        let mut wr = RECT::default();
        let _ = GetWindowRect(hwnd, &mut wr);
        let mut pt = POINT { x: 0, y: 0 };
        let _ = ClientToScreen(hwnd, &mut pt);
        r.check("client area reaches the window top (no native caption)", pt.y == wr.top);
        r.lines.push(format!("     window rect {:?} client origin ({}, {})", (wr.left, wr.top, wr.right, wr.bottom), pt.x, pt.y));
    }

    // Typing through WM_CHAR.
    for c in "echo window-ok\r".chars() {
        send(WM_CHAR, c as usize, 0);
    }
    r.check("WM_CHAR reaches the shell", wait_text("window-ok", 8000));
    let before = count_in_buffer("window-ok");
    r.lines.push(format!("     'window-ok' occurrences before resize: {before}"));

    // Hit testing through WM_NCHITTEST (screen coordinates).
    let to_screen = |x: i32, y: i32| -> isize {
        let mut p = POINT { x, y };
        unsafe {
            let _ = ClientToScreen(hwnd, &mut p);
        }
        mk(p.x, p.y)
    };
    let (w, tabs_rect, plus, close) = crate::wnd::APP.with(|a| {
        let g = a.borrow();
        let app = g.as_ref().unwrap();
        let l = app.tab_layout();
        (app.width as i32, l.tabs[0], l.plus, l.close)
    });
    let ht = |x: i32, y: i32| send(WM_NCHITTEST, 0, to_screen(x, y)) as i32;
    r.check("NCHITTEST: close button", ht(close.x as i32 + 10, 10) == HTCLOSE as i32);
    r.check("NCHITTEST: maximize button", ht(close.x as i32 - 10, 10) == HTMAXBUTTON as i32);
    r.check("NCHITTEST: minimize button", ht(close.x as i32 - 56 - 10, 10) == HTMINBUTTON as i32);
    r.check("NCHITTEST: tab is client area", ht(tabs_rect.x as i32 + 30, 14) == HTCLIENT as i32);
    r.check("NCHITTEST: empty title bar drags", ht((plus.x + plus.w) as i32 + 120, 14) == HTCAPTION as i32);
    r.check("NCHITTEST: top edge resizes", ht(w / 2, 0) == HTTOP as i32);
    r.check("NCHITTEST: terminal area is client", ht(w / 2, 200) == HTCLIENT as i32);

    {
        let saved = crate::wnd::with_app_of(hwnd, |a| {
            let saved = (a.settings.tab_position.clone(), a.settings.always_show_tabs);
            a.settings.always_show_tabs = true;
            a.settings.tab_position = "left".into();
            a.relayout();
            saved
        })
        .unwrap();
        let (x, y) = crate::wnd::with_app_of(hwnd, |a| ((a.content_rect().x / 2.) as i32, a.height as i32 - 20)).unwrap();
        r.check("empty sidebar still drags the window", ht(x, y) == HTCAPTION as i32);
        for msg in [WM_NCRBUTTONDOWN, WM_NCRBUTTONUP] {
            send(msg, HTCAPTION as usize, to_screen(x, y));
        }
        let opened = crate::wnd::with_app_of(
            hwnd,
            |a| matches!(&a.overlay,Overlay::Menu{items,..} if items.iter().any(|i|matches!(i.cmd,Some(Cmd::GroupsMenu)))),
        )
        .unwrap();
        r.check("empty sidebar right-click opens wt-rs navigation menu", opened);
        let closed = || crate::wnd::with_app_of(hwnd, |a| matches!(a.overlay, Overlay::None)).unwrap();
        let blank_x = 12;
        r.check("outside menu is still empty sidebar", ht(blank_x, y) == HTCAPTION as i32);
        send(WM_NCLBUTTONDOWN, HTCAPTION as usize, to_screen(blank_x, y));
        send(WM_NCLBUTTONUP, HTCAPTION as usize, to_screen(blank_x, y));
        r.check("one left click in blank sidebar dismisses navigation menu", closed());
        crate::wnd::with_app_of(hwnd, |a| a.open_tab_menu(0, a.tab_layout().tabs[0]));
        send(WM_NCLBUTTONDOWN, HTCAPTION as usize, to_screen(blank_x, y));
        send(WM_NCLBUTTONUP, HTCAPTION as usize, to_screen(blank_x, y));
        r.check("blank sidebar dismisses tab context menu", closed());
        crate::wnd::with_app_of(hwnd, |a| a.open_strip_menu(x as f32, y as f32));
        send(WM_LBUTTONDOWN, 1, mk(w - 24, y));
        r.check(
            "outside left press closes menu without forwarding to shell",
            closed()
                && crate::wnd::with_app_of(hwnd, |a| a.layout_click == Some(MouseButton::Left) && a.mouse_buttons_down == 0) == Some(true),
        );
        send(WM_LBUTTONUP, 0, mk(w - 24, y));
        r.check("outside release clears click guard", crate::wnd::with_app_of(hwnd, |a| a.layout_click.is_none()) == Some(true));
        crate::wnd::with_app_of(hwnd, |a| a.open_strip_menu(x as f32, y as f32));
        send(WM_KILLFOCUS, 0, 0);
        r.check("losing focus closes navigation menu", closed());
        // Exercise actual hit testing and capture without committing to user settings.
        let edge = crate::wnd::with_app_of(hwnd, |a| a.content_rect().x as i32).unwrap();
        r.check("sidebar boundary receives client mouse events", ht(edge, y) == HTCLIENT as i32);
        send(WM_LBUTTONDOWN, 1, mk(edge, y));
        send(WM_MOUSEMOVE, 1, mk(edge + 40, y));
        r.check(
            "captured pointer changes sidebar and leaves tab drag idle",
            crate::wnd::with_app_of(hwnd, |a| a.rail_drag.is_some() && a.drag_tab.is_none() && a.content_rect().x as i32 == edge + 40)
                .unwrap(),
        );
        send(WM_KEYDOWN, windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 as usize, 0);
        send(WM_LBUTTONUP, 0, mk(edge + 40, y));
        r.check(
            "cancelled sidebar resize restores original grid",
            crate::wnd::with_app_of(hwnd, |a| a.rail_drag.is_none() && a.content_rect().x as i32 == edge && a.layout_click.is_none())
                .unwrap(),
        );
        crate::wnd::with_app_of(hwnd, |a| {
            a.overlay = Overlay::None;
            (a.settings.tab_position, a.settings.always_show_tabs) = saved;
            a.relayout();
        });
    }
    // Resize churn must not duplicate or lose scrollback (ConPTY repaints on resize).
    unsafe {
        for (w, h) in [(700, 500), (1000, 650), (620, 480), (1100, 700)] {
            let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            spin(350);
        }
    }
    let after = count_in_buffer("window-ok");
    r.lines.push(format!("     'window-ok' occurrences after resize churn: {after}"));
    r.check("resize churn neither duplicates nor drops history", after == before);

    // Mouse: click "+" to open a second tab.
    let (px, py) = ((plus.x + 8.0) as i32, (plus.y + 8.0) as i32);
    send(WM_LBUTTONDOWN, 1, mk(px, py));
    send(WM_LBUTTONUP, 0, mk(px, py));
    spin(600);
    let ntabs = crate::wnd::APP.with(|a| a.borrow().as_ref().map_or(0, |x| x.tabs.len()));
    r.check("clicking + opens a new tab", ntabs == 2);

    // Resize the hidden window and verify the terminals follow.
    unsafe {
        let _ = SetWindowPos(hwnd, None, 0, 0, 900, 600, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    spin(300);
    let (cw, chh, tw, th) = crate::wnd::APP.with(|a| {
        let g = a.borrow();
        let app = g.as_ref().unwrap();
        let p = app.focus_pane().unwrap();
        (p.cols, p.rows, app.width, app.height)
    });
    r.check("window resize reflows panes", tw < 950.0 && cw > 20 && cw < 120 && chh > 10 && chh < 40);
    r.lines.push(format!("     client {tw}x{th} -> grid {cw}x{chh}"));
    let pty_ok = crate::wnd::APP.with(|a| {
        let g = a.borrow();
        let p = g.as_ref().unwrap().focus_pane().unwrap();
        let t = p.term.lock().unwrap();
        t.cols == p.cols && t.rows == p.rows
    });
    r.check("terminal grid equals pane grid after resize", pty_ok);

    // Wheel + paint again after all that.
    send(WM_MOUSEWHEEL, 120usize << 16, to_screen(300, 300));
    send(WM_PAINT, 0, 0);

    // Orderly shutdown through WM_CLOSE (lparam 1 = confirmed).
    // Snap to grid: a WM_SIZING proposal comes back as a whole number of terminal cells.
    {
        use windows::Win32::Foundation::RECT;
        let (cw, ch, pad, tb) = crate::wnd::APP.with(|a| {
            let b = a.borrow();
            let app = b.as_ref().unwrap();
            let p = app.focus_pane().unwrap();
            (app.renderer.metrics.cell_w, app.renderer.metrics.cell_h, app.pane_pad(p), app.titlebar_h())
        });
        let (mut wr, mut cr) = (RECT::default(), RECT::default());
        unsafe {
            let _ = GetWindowRect(hwnd, &mut wr);
            let _ = GetClientRect(hwnd, &mut cr);
        }
        let nc = ((wr.right - wr.left - cr.right) as f32, (wr.bottom - wr.top - cr.bottom) as f32);
        let mut rc = RECT { left: 100, top: 100, right: 100 + 917, bottom: 100 + 611 };
        let handled = send(WM_SIZING, 2 /* WMSZ_RIGHT */, &mut rc as *mut RECT as isize);
        let grid_w = (rc.right - rc.left) as f32 - nc.0 - 2.0 * pad;
        let grid_h = (rc.bottom - rc.top) as f32 - nc.1 - tb - 2.0 * pad;
        r.lines.push(format!(
            "     snapped 917x611 -> {}x{} (cell {cw:.2}x{ch:.2}, grid {grid_w:.2}x{grid_h:.2})",
            rc.right - rc.left,
            rc.bottom - rc.top
        ));
        r.check("WM_SIZING is handled", handled == 1);
        // n cells fit with less than a pixel to spare (windows are whole pixels, cells need not be)
        let slack = |v: f32, c: f32| v - (v / c).floor() * c;
        r.check("snapped width holds whole cells with <1px slack", slack(grid_w, cw) < 1.0 + 1e-3);
        r.check("snapped height holds whole cells with <1px slack", slack(grid_h, ch) < 1.0 + 1e-3);
    }

    // Translucency: a Mica backdrop at 70% must reach DWM and the HWND target must keep painting.
    {
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWINDOWATTRIBUTE};
        crate::wnd::APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                app.settings.backdrop = "mica".into();
                app.settings.window_opacity = 70;
                app.target = None;
                app.rt = None;
            }
        });
        send(WM_PAINT, 0, 0);
        let (translucent, painted2) =
            crate::wnd::APP.with(|a| a.borrow().as_ref().map_or((false, false), |x| (x.is_translucent(), x.target.is_some())));
        r.check("translucent settings are recognised", translucent);
        r.check("HWND target is rebuilt (premultiplied alpha) and paints", painted2);
        let mut kind: i32 = -1;
        let ok = unsafe { DwmGetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(38), &mut kind as *mut _ as *mut std::ffi::c_void, 4).is_ok() };
        r.lines.push(format!("     DWM system backdrop type reads back as {kind} (2 = Mica, call ok = {ok})"));
        r.check("DWM accepted the Mica system backdrop", ok && kind == 2);
        crate::wnd::APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                app.settings.backdrop = "none".into();
                app.settings.window_opacity = 100;
                app.target = None;
                app.rt = None;
            }
        });
        send(WM_PAINT, 0, 0);
        let mut kind2: i32 = -1;
        let _ = unsafe { DwmGetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(38), &mut kind2 as *mut _ as *mut std::ffi::c_void, 4) };
        r.check("backdrop is removed again when the setting goes away", kind2 == 1);
    }

    // ---- a tab dragged out into a window of its own, and dropped back in
    {
        use crate::wnd::{windows, with_app_of};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::ScreenToClient;
        let sendto =
            |h: HWND, msg: u32, wp: usize, lp: isize| -> isize { unsafe { SendMessageW(h, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0 } };
        // a mouse message for window `h` whose pointer is at this point of the screen
        let at = |h: HWND, p: POINT| -> isize {
            let mut c = p;
            unsafe {
                let _ = ScreenToClient(h, &mut c);
            }
            mk(c.x, c.y)
        };
        let origin = |h: HWND| -> (i32, i32) {
            let mut rc = RECT::default();
            unsafe {
                let _ = GetWindowRect(h, &mut rc);
            }
            (rc.left, rc.top)
        };
        let screen = |h: HWND, x: f32, y: f32| -> POINT {
            let mut p = POINT { x: x as i32, y: y as i32 };
            unsafe {
                let _ = ClientToScreen(h, &mut p);
            }
            p
        };
        unsafe {
            let _ = SetWindowPos(hwnd, None, 200, 200, 900, 600, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        spin(200);
        while with_app_of(hwnd, |a| a.tabs.len()).unwrap_or(0) < 3 {
            with_app_of(hwnd, |a| a.new_tab(Some("Command Prompt"), None, None));
            spin(400);
        }
        let (before_tabs, ti, pane, tab) = with_app_of(hwnd, |a| {
            a.switch_tab(1);
            (a.tabs.len(), a.active, a.tabs[a.active].focus, a.tab_layout().tabs[a.active])
        })
        .unwrap();
        r.check("the tab to drag is tab 2 of 3", ti == 1 && before_tabs == 3);
        let grab = screen(hwnd, tab.x + tab.w / 2.0, tab.y + tab.h / 2.0);

        // the look is the person's to set
        let looks = with_app_of(hwnd, |a| {
            let auto = a.chrome();
            let own_hue = a.tab_hue(&auto, 1);
            a.settings.accent_color = "#12AB34".into();
            a.settings.titlebar_color = "#F0F0F0".into();
            a.settings.tab_colors = "accent".into();
            let set = a.chrome();
            let accent_hue = a.tab_hue(&set, 1);
            a.settings.tab_colors = "none".into();
            let plain = a.tab_hue(&set, 1);
            a.tabs[1].color = Some(wt_term::Rgb(1, 2, 3));
            let chosen = a.tab_hue(&set, 1);
            a.tabs[1].color = None;
            a.settings.accent_color = "not a colour".into();
            let bad = a.chrome().accent;
            a.settings.accent_color.clear();
            a.settings.titlebar_color.clear();
            a.settings.tab_colors = "scheme".into();
            a.settings.notification_time = 4.0;
            let ms = a.toast_ms();
            a.settings.notification_time = 2.2;
            (auto.accent, own_hue, set.accent, set.frame, set.fg, accent_hue, plain, chosen, bad, ms)
        })
        .unwrap();
        r.check("accentColor replaces the scheme's accent", looks.2 == wt_term::Rgb(0x12, 0xAB, 0x34) && looks.2 != looks.0);
        r.check(
            "titlebarColor sets the bar, and a light bar gets dark text",
            looks.3 == wt_term::Rgb(0xF0, 0xF0, 0xF0) && looks.4.luma() < 0.4,
        );
        r.check("tabColors accent: every tab takes the accent", looks.5 == looks.2);
        r.check("tabColors none: tabs lose their colour", looks.6 != looks.1 && looks.6 != looks.2);
        r.check("a colour given to a tab always wins", looks.7 == wt_term::Rgb(1, 2, 3));
        r.check("a colour that is not one falls back to automatic", looks.8 == looks.0);
        r.check("notificationTime sets how long a notification stays", looks.9 == 4000);
        // every painted variant draws without trouble
        for (glow, anim) in [(false, false), (true, true)] {
            with_app_of(hwnd, |a| {
                a.settings.tab_glow = glow;
                a.settings.animations = anim;
                a.drop_hint = Some(1);
                a.toast("look");
            });
            send(WM_PAINT, 0, 0);
        }
        with_app_of(hwnd, |a| {
            a.drop_hint = None;
            a.toast = None;
        });
        r.check("the window paints with glow and motion off and on", with_app_of(hwnd, |a| a.target.is_some()) == Some(true));

        // tabTearOff off: a tab cannot be pulled out
        with_app_of(hwnd, |a| a.settings.tab_tear_off = false);
        sendto(hwnd, WM_LBUTTONDOWN, 1, at(hwnd, grab));
        sendto(hwnd, WM_MOUSEMOVE, 1, at(hwnd, POINT { x: grab.x + 40, y: grab.y + 300 }));
        sendto(hwnd, WM_LBUTTONUP, 0, at(hwnd, POINT { x: grab.x + 40, y: grab.y + 300 }));
        r.check(
            "with tabTearOff off, pulling a tab away opens no window",
            windows().len() == 1 && with_app_of(hwnd, |a| a.tabs.len()) == Some(before_tabs),
        );
        with_app_of(hwnd, |a| {
            a.settings.tab_tear_off = true;
            a.switch_tab(1);
        });

        sendto(hwnd, WM_LBUTTONDOWN, 1, at(hwnd, grab));
        // a little along the strip: still a reorder drag, no new window
        sendto(hwnd, WM_MOUSEMOVE, 1, at(hwnd, POINT { x: grab.x + 6, y: grab.y + 4 }));
        r.check("dragging along the strip opens no window", windows().len() == 1);
        // well below it: the tab comes out
        let out = POINT { x: grab.x + 40, y: grab.y + 300 };
        sendto(hwnd, WM_MOUSEMOVE, 1, at(hwnd, out));
        let wins = windows();
        r.check("pulling a tab off the strip opens a second window", wins.len() == 2);
        let torn = *wins.last().unwrap();
        r.check("the new window is not shown in a test", unsafe { !IsWindowVisible(torn).as_bool() });
        r.check("the first window is left with the other tabs", with_app_of(hwnd, |a| a.tabs.len()) == Some(before_tabs - 1));
        let moved = with_app_of(torn, |a| {
            (
                a.tabs.len(),
                a.panes.contains_key(&pane),
                a.panes.get(&pane).map(|p| p.notify.hwnd.load(std::sync::atomic::Ordering::Relaxed)),
            )
        })
        .unwrap();
        r.check("the new window holds that tab and its pane", moved.0 == 1 && moved.1);
        r.check("the pane now wakes the new window", moved.2 == Some(torn.0 as isize));
        r.check("the pane left the first window", with_app_of(hwnd, |a| a.panes.contains_key(&pane)) == Some(false));
        // the window follows the pointer
        let o1 = origin(torn);
        sendto(hwnd, WM_MOUSEMOVE, 1, at(hwnd, POINT { x: out.x + 130, y: out.y + 70 }));
        let o2 = origin(torn);
        r.check("the carried window follows the pointer", o2.0 - o1.0 == 130 && o2.1 - o1.1 == 70);
        // how see-through it is while carried is a setting of its own
        let layered = |h: HWND| unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_LAYERED.0 as isize != 0 };
        let alpha_of = |h: HWND| -> u8 {
            let mut a = 0u8;
            unsafe {
                let _ = GetLayeredWindowAttributes(h, None, Some(&mut a), None);
            }
            a
        };
        r.check("carried at the default 85%", layered(torn) && alpha_of(torn) == 216);
        with_app_of(torn, |a| a.settings.tab_drop_opacity = 40);
        let first_strip = with_app_of(hwnd, |a| a.tab_layout().tabs[0]).unwrap();
        sendto(hwnd, WM_MOUSEMOVE, 1, at(hwnd, screen(hwnd, first_strip.x + 4.0, first_strip.y + first_strip.h / 2.0)));
        r.check("over a strip it takes tabDropOpacity", alpha_of(torn) == 102);
        with_app_of(torn, |a| a.settings.tab_drag_opacity = 100);
        sendto(hwnd, WM_MOUSEMOVE, 1, at(hwnd, POINT { x: out.x + 130, y: out.y + 70 }));
        r.check("tabDragOpacity 100 carries it solid", !layered(torn));
        // let go over nothing: it stays a window
        sendto(hwnd, WM_LBUTTONUP, 0, at(hwnd, POINT { x: out.x + 130, y: out.y + 70 }));
        sendto(hwnd, WM_MOUSEMOVE, 0, at(hwnd, POINT { x: out.x, y: out.y }));
        r.check("released away from any strip, it stays a window", windows().len() == 2 && origin(torn) == o2);
        r.check(
            "the first window is no longer mid-drag",
            with_app_of(hwnd, |a| a.drag_tab.is_none() && a.mouse_buttons_down & 1 == 0) == Some(true),
        );
        // the shell in it is the same one, still running, and its output reaches the new window
        with_app_of(torn, |a| {
            if let Some(p) = a.panes.get(&pane) {
                p.write(b"echo torn-off-ok\r");
            }
        });
        let mut alive = false;
        for _ in 0..40 {
            spin(100);
            alive = with_app_of(torn, |a| screen_text(a, pane).contains("\ntorn-off-ok")).unwrap_or(false);
            if alive {
                break;
            }
        }
        r.check("the shell in the moved tab is still running", alive);
        sendto(torn, WM_PAINT, 0, 0);
        r.check("the new window paints", with_app_of(torn, |a| a.target.is_some()) == Some(true));

        // and back: its only tab takes the whole window along; dropped on the first window's strip
        let t0 = with_app_of(torn, |a| a.tab_layout().tabs[0]).unwrap();
        let g2 = screen(torn, t0.x + t0.w / 2.0, t0.y + t0.h / 2.0);
        sendto(torn, WM_LBUTTONDOWN, 1, at(torn, g2));
        sendto(torn, WM_MOUSEMOVE, 1, at(torn, POINT { x: g2.x + 10, y: g2.y + 200 }));
        r.check("dragging a window's only tab opens no third window", windows().len() == 2);
        let before_move = origin(torn);
        // over the first window's strip, left of its first tab's middle: position 0
        let first = with_app_of(hwnd, |a| a.tab_layout().tabs[0]).unwrap();
        let over = screen(hwnd, first.x + 4.0, first.y + first.h / 2.0);
        sendto(torn, WM_MOUSEMOVE, 1, at(torn, over));
        r.check("the whole window is carried", origin(torn) != before_move);
        r.check("the strip under the pointer shows where the tab would land", with_app_of(hwnd, |a| a.drop_hint) == Some(Some(0)));
        // past the last tab: the end
        let last = with_app_of(hwnd, |a| *a.tab_layout().tabs.last().unwrap()).unwrap();
        let over_end = screen(hwnd, last.x + last.w - 3.0, last.y + last.h / 2.0);
        sendto(torn, WM_MOUSEMOVE, 1, at(torn, over_end));
        r.check("the marker moves with the pointer", with_app_of(hwnd, |a| a.drop_hint) == Some(Some(before_tabs - 1)));
        // away again: the marker goes
        sendto(torn, WM_MOUSEMOVE, 1, at(torn, POINT { x: over.x, y: over.y + 300 }));
        r.check("the marker goes when the pointer leaves the strip", with_app_of(hwnd, |a| a.drop_hint) == Some(None));
        sendto(torn, WM_MOUSEMOVE, 1, at(torn, over));
        sendto(torn, WM_LBUTTONUP, 0, at(torn, over));
        spin(200);
        r.check("dropped on the strip, the carried window is gone", windows().len() == 1 && unsafe { !IsWindow(Some(torn)).as_bool() });
        let back = with_app_of(hwnd, |a| {
            (
                a.tabs.len(),
                a.active,
                a.tabs[0].focus,
                a.panes.get(&pane).map(|p| p.notify.hwnd.load(std::sync::atomic::Ordering::Relaxed)),
                a.drop_hint,
            )
        })
        .unwrap();
        r.check("the tab is back in the first window, where it was dropped", back.0 == before_tabs && back.1 == 0 && back.2 == pane);
        r.check("the pane wakes the first window again", back.3 == Some(hwnd.0 as isize) && back.4.is_none());
        with_app_of(hwnd, |a| {
            if let Some(p) = a.panes.get(&pane) {
                p.write(b"echo back-home-ok\r");
            }
        });
        let mut home = false;
        for _ in 0..40 {
            spin(100);
            home = with_app_of(hwnd, |a| screen_text(a, pane).contains("\nback-home-ok") && screen_text(a, pane).contains("\ntorn-off-ok"))
                .unwrap_or(false);
            if home {
                break;
            }
        }
        r.check("same shell, same screen, after the round trip", home);
        send(WM_PAINT, 0, 0);

        // Escape while carrying: the drag ends, the tab stays out as a window
        let t1 = with_app_of(hwnd, |a| a.tab_layout().tabs[0]).unwrap();
        let g3 = screen(hwnd, t1.x + t1.w / 2.0, t1.y + t1.h / 2.0);
        sendto(hwnd, WM_LBUTTONDOWN, 1, at(hwnd, g3));
        sendto(hwnd, WM_MOUSEMOVE, 1, at(hwnd, POINT { x: g3.x, y: g3.y - 200 }));
        r.check("pulled upwards works too", windows().len() == 2);
        sendto(hwnd, WM_KEYDOWN, 0x1B, 0);
        let esc = *windows().last().unwrap();
        let eo = origin(esc);
        sendto(hwnd, WM_MOUSEMOVE, 0, at(hwnd, POINT { x: g3.x + 90, y: g3.y + 90 }));
        r.check("Escape ends the drag and leaves the window where it is", windows().len() == 2 && origin(esc) == eo);
        // closing that window ends its shell and nothing else
        sendto(esc, WM_CLOSE, 0, 1);
        spin(300);
        r.check(
            "closing one window leaves the other running",
            windows().len() == 1 && with_app_of(hwnd, |a| a.tabs.len()) == Some(before_tabs - 1),
        );

        // the menu's "Move to new window"
        with_app_of(hwnd, |a| a.run_cmd(Cmd::MoveTabToNewWindow(0)));
        spin(300);
        let wins = windows();
        r.check(
            "Move to new window makes a second window with that tab",
            wins.len() == 2
                && with_app_of(wins[1], |a| a.tabs.len()) == Some(1)
                && with_app_of(hwnd, |a| a.tabs.len()) == Some(before_tabs - 2),
        );
        with_app_of(hwnd, |a| a.run_cmd(Cmd::MoveTabToNewWindow(0)));
        spin(200);
        r.check("a window's only tab has nowhere to move to", windows().len() == 2 && with_app_of(hwnd, |a| a.tabs.len()) == Some(1));
        // the settings page belongs to its window
        with_app_of(wins[1], |a| a.open_settings_tab());
        r.check(
            "the settings page stays with its window",
            with_app_of(wins[1], |a| (a.tabs.len(), a.can_detach(a.active))) == Some((2, false)),
        );
        // New window: in this process
        with_app_of(hwnd, |a| a.run_action(Action::NewWindow));
        spin(500);
        r.check(
            "New window opens in this process",
            windows().len() == 3 && with_app_of(*windows().last().unwrap(), |a| a.tabs.len()) == Some(1),
        );
        // a second start hands its arguments to the first and gets a window there
        r.check(
            "with no wt-rs listening, a start runs on its own",
            !crate::wnd::forward(&["-p".to_string(), "Command Prompt".to_string()]),
        );
        crate::wnd::create_hub();
        let dir = std::env::temp_dir().display().to_string();
        let handed = crate::wnd::forward(&[
            "-p".to_string(),
            "Command Prompt".to_string(),
            "-d".to_string(),
            dir.clone(),
            "--".to_string(),
            "cmd.exe".to_string(),
            "/k".to_string(),
            "echo handed over".to_string(),
        ]);
        spin(300);
        let newest = *windows().last().unwrap();
        r.check("a later start is handed to the running one", handed && windows().len() == 4);
        let mut said = false;
        for _ in 0..40 {
            spin(100);
            said = with_app_of(newest, |a| a.focus_pane_id().map(|id| screen_text(a, id)))
                .flatten()
                .is_some_and(|t| t.contains("handed over") && t.to_lowercase().contains(&dir.trim_end_matches('\\').to_lowercase()));
            if said {
                break;
            }
        }
        r.check("its window runs the command it was started with, in its folder", said);
        r.check(
            "a start meant for Windows' console handoff is not handed on",
            !crate::wnd::forward(&["-Embedding".to_string()]) && windows().len() == 4,
        );
        // Exercise ordinary WM_CLOSE rather than the confirmed teardown shortcut.
        with_app_of(newest, |a| {
            a.run_action(Action::SplitPane { direction: SplitDirection::Down, profile: None });
            a.settings.confirm_close_all_tabs = true;
            a.settings.session_recovery = true;
            a.settings.restore_layout = true;
            a.recovery.off = true;
        });
        sendto(newest, WM_CLOSE, 0, 0);
        r.check(
            "without recovery the running panes still get a close warning",
            with_app_of(newest, |a| matches!(a.overlay, Overlay::Confirm { yes: Cmd::CloseWindowNow, .. })) == Some(true),
        );
        with_app_of(newest, |a| {
            a.overlay = Overlay::None;
            a.recovery.off = false;
        });
        sendto(newest, WM_CLOSE, 0, 0);
        r.check("ordinary close with recovery exits a split window without prompting", !windows().contains(&newest));
        for w in windows().into_iter().skip(1) {
            sendto(w, WM_CLOSE, 0, 1);
        }
        spin(400);
        r.check("the extra windows close; the first is still there", windows() == vec![hwnd]);

        let (position, active, n) = with_app_of(hwnd, |a| {
            let saved = (a.settings.tab_position.clone(), a.active, a.tabs.len());
            for _ in 0..2 {
                a.new_tab(Some("Command Prompt"), None, Some("cmd.exe /d"));
                a.tabs.last_mut().unwrap().group = Some("Sidebar test".into());
            }
            saved
        })
        .unwrap();
        for side in ["left", "right"] {
            let (header, member) = with_app_of(hwnd, |a| {
                a.settings.tab_position = side.into();
                a.switch_tab(0);
                a.relayout();
                let layout = a.tab_layout();
                (layout.headers.last().unwrap().1, layout.tabs[n + 1])
            })
            .unwrap();
            for rect in [header, member] {
                let pos = mk((rect.x + rect.w * 0.4) as i32, (rect.y + rect.h * 0.5) as i32);
                send(WM_MOUSEMOVE, 0, pos);
                send(WM_LBUTTONDOWN, 1, pos);
                send(WM_LBUTTONUP, 0, pos);
            }
            spin(600);
            r.check(
                &format!("{side} sidebar switches to grouped shell after header click"),
                with_app_of(hwnd, |a| a.active == n + 1 && a.pending_fold.is_none() && a.tab_layout().tabs[n..].iter().all(|r| r.w > 0.))
                    == Some(true),
            );
        }
        with_app_of(hwnd, |a| {
            a.settings.tab_position = position;
            a.close_tab(n + 1);
            a.close_tab(n);
            a.switch_tab(active);
            a.relayout();
        });
        // Optional integration with the repository's Windows console input probe.
        if std::env::var_os("WT_RS_TEST_MOUSE_PROBE").is_some() {
            let probe = std::path::absolute("crates/wt-conpty/tests/mouseprobe.py").map_err(|e| e.to_string())?;
            let (index, id) = with_app_of(hwnd, |a| {
                let i = a.tabs.len();
                a.new_tab(Some("Command Prompt"), None, Some(&format!(r#"cmd.exe /d /q /k python "{}" off"#, probe.display())));
                (i, a.tabs[i].focus)
            })
            .unwrap();
            for _ in 0..60 {
                spin(100);
                if with_app_of(hwnd, |a| screen_text(a, id).contains("ready mode=")) == Some(true) {
                    break;
                }
            }
            let coord = with_app_of(hwnd, |a| {
                let p = &a.panes[&id];
                p.term.lock().unwrap().advance(b"\x1b[?1049h\x1b[?1007l\x1b[?1000l");
                ((p.rect.x + p.rect.w / 2.) as i32, (p.rect.y + p.rect.h / 2.) as i32)
            })
            .unwrap();
            for explicit in [false, true] {
                let (start, end) = with_app_of(hwnd, |a| {
                    a.settings.copy_on_select = true;
                    let p = &a.panes[&id];
                    let mut t = p.term.lock().unwrap();
                    if explicit {
                        t.advance(b"\x1b[?1000h\x1b[?1006h");
                    }
                    t.advance(b"\x1b[Hselect me\x1b[2;1H");
                    let (cw, ch) = a.cell_size();
                    let pad = a.pane_pad(p);
                    let y = (p.rect.y + pad + ch * 0.5) as i32;
                    let cell = |n: f32| mk((p.rect.x + pad + cw * (n + 0.5)) as i32, y);
                    (cell(0.), cell(8.))
                })
                .unwrap();
                crate::clipboard::set_text(hwnd, "before");
                let (from, to) = if explicit { (end, start) } else { (start, end) };
                send(WM_LBUTTONDOWN, 1, from);
                if !explicit {
                    send(WM_MOUSEMOVE, 1, to);
                }
                send(WM_LBUTTONUP, 0, to);
                r.check(
                    &format!("click mode {explicit} drag copies exact text on release"),
                    crate::clipboard::get_text(hwnd).as_deref() == Some("select me"),
                );
                let marker = if explicit { "u" } else { "j" };
                crate::clipboard::set_text(hwnd, marker);
                send(WM_RBUTTONDOWN, 2, to);
                send(WM_RBUTTONUP, 0, to);
                let expected = format!("ch='{marker}'");
                for _ in 0..20 {
                    spin(50);
                    if with_app_of(hwnd, |a| screen_text(a, id).contains(&expected)) == Some(true) {
                        break;
                    }
                }
                r.check(
                    &format!("click mode {explicit} first right-click after auto-copy pastes current clipboard once"),
                    with_app_of(hwnd, |a| a.panes[&id].selection.is_none() && screen_text(a, id).matches(&expected).count() == 1)
                        == Some(true),
                );
                with_app_of(hwnd, |a| {
                    a.settings.copy_on_select = false;
                    a.panes.get_mut(&id).unwrap().last_click = None;
                });
                send(WM_LBUTTONDOWN, 1, from);
                send(WM_MOUSEMOVE, 1, to);
                send(WM_LBUTTONUP, 0, to);
                crate::clipboard::set_text(hwnd, "before");
                send(WM_RBUTTONDOWN, 2, to);
                send(WM_RBUTTONUP, 0, to);
                r.check(
                    &format!("click mode {explicit} right-click copies selection locally"),
                    crate::clipboard::get_text(hwnd).as_deref() == Some("select me")
                        && with_app_of(hwnd, |a| a.panes[&id].selection.is_none()) == Some(true),
                );
            }
            for (mode, marker) in [("explicit", "x"), ("fallback", "z"), ("middle", "k")] {
                if mode == "fallback" {
                    with_app_of(hwnd, |a| a.panes[&id].term.lock().unwrap().advance(b"\x1b[?1000l\x1b[?1006l"));
                }
                crate::clipboard::set_text(hwnd, marker);
                let (down, up, flag) =
                    if mode == "middle" { (WM_MBUTTONDOWN, WM_MBUTTONUP, 16) } else { (WM_RBUTTONDOWN, WM_RBUTTONUP, 2) };
                send(down, flag, mk(coord.0, coord.1));
                send(up, 0, mk(coord.0, coord.1));
                let expected = format!("ch='{marker}'");
                let mut delivered = false;
                for _ in 0..20 {
                    spin(50);
                    if with_app_of(hwnd, |a| screen_text(a, id).contains(&expected)) == Some(true) {
                        delivered = true;
                        break;
                    }
                }
                let output = with_app_of(hwnd, |a| screen_text(a, id)).unwrap();
                r.check(
                    &format!("{mode} pane paste delivers text once without forwarding mouse input"),
                    delivered && output.matches(&expected).count() == 1 && !output.contains("MOUSE x="),
                );
            }
            // Earlier fixtures reposition the cursor, so compare the reader's
            // entire screen immediately before and after cancelling.
            let before_cancel = with_app_of(hwnd, |a| screen_text(a, id)).unwrap();
            crate::clipboard::set_text(hwnd, "first\r\nsecond");
            with_app_of(hwnd, |a| {
                a.settings.warn_about_multi_line_paste = true;
                a.panes[&id].term.lock().unwrap().advance(b"\x1b[?2004l");
            });
            send(WM_RBUTTONDOWN, 2, mk(coord.0, coord.1));
            send(WM_RBUTTONUP, 0, mk(coord.0, coord.1));
            r.check(
                "right-click paste preserves multiline confirmation",
                with_app_of(hwnd, |a| matches!(a.overlay, Overlay::Confirm { yes: Cmd::PasteConfirmed(_), .. })) == Some(true),
            );
            send(WM_KEYDOWN, VK_ESCAPE_U16 as usize, 0);
            send(WM_KEYUP, VK_ESCAPE_U16 as usize, 0);
            spin(100);
            r.check(
                "cancelled paste sends no text",
                with_app_of(hwnd, |a| matches!(a.overlay, Overlay::None) && screen_text(a, id) == before_cancel) == Some(true),
            );
            send(WM_LBUTTONDOWN, 1, mk(coord.0, coord.1));
            send(WM_LBUTTONUP, 0, mk(coord.0, coord.1));
            send(WM_MOUSEWHEEL, 120 << 16, to_screen(coord.0, coord.1));
            let mut output = String::new();
            for _ in 0..30 {
                spin(100);
                output = with_app_of(hwnd, |a| screen_text(a, id)).unwrap();
                if output.matches("MOUSE x=").count() >= 5 {
                    break;
                }
            }
            r.check(
                "console reader gets a press and release from an alternate screen without mouse tracking",
                output.contains("btn=0x1 ctrl=0x0 flags=0x0") && output.contains("btn=0x0 ctrl=0x0 flags=0x0"),
            );
            r.check("selection and copy leak no mouse records into the application", output.matches("MOUSE x=").count() == 5);
            r.check("console reader gets three wheel records in a single notch", output.matches("flags=0x4").count() == 3);
            with_app_of(hwnd, |a| a.close_tab(index));
        }
        // Exercise the same paint/timer scheduling as the interactive loop.
        // No general message pump runs here to rescue a starved timer.
        with_app_of(hwnd, |a| {
            a.settings.show_fps = true;
            a.arm_animation();
            a.pending_fold = Some((u32::MAX, Instant::now()));
        });
        std::thread::sleep(Duration::from_millis(50));
        for _ in 0..12 {
            send(WM_PAINT, 0, 0);
            crate::wnd::after_paint();
            if with_app_of(hwnd, |a| a.pending_fold.is_none()) == Some(true) {
                break;
            }
        }
        r.check("continuous FPS painting services delayed group actions", with_app_of(hwnd, |a| a.pending_fold.is_none()) == Some(true));
        let (point, old) = with_app_of(hwnd, |a| {
            let first = a.tab_layout().tabs[0];
            (screen(hwnd, first.x + 3., first.y + 12.), a.panes.keys().copied().collect::<Vec<_>>())
        })
        .unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--selftest-drop")
            .arg((hwnd.0 as isize).to_string())
            .arg(point.x.to_string())
            .arg(point.y.to_string())
            .spawn()
            .map_err(|e| e.to_string())?;
        // Deliberately withhold every WM_TIMER until the incoming tab is
        // visible. Continuous FPS painting used to strand the transfer here.
        let mut received = false;
        let mut ready_message = false;
        for _ in 0..500 {
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, WM_APP, 0xbfff, PM_REMOVE).as_bool() {
                    ready_message |= msg.message == crate::wnd::DROP_READY;
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
            received = with_app_of(hwnd, |a| a.tabs[0].custom_title.as_deref() == Some("Remote split")).unwrap_or(false);
            if received || child.try_wait().ok().flatten().is_some() {
                break;
            }
        }
        with_app_of(hwnd, |a| a.settings.show_fps = false);
        r.check("drop completes via posted message without animation or settings timers", ready_message && received);
        r.check("drop from independent process preserves tab name and position", received);
        if received {
            let ids = with_app_of(hwnd, |a| {
                let ids = a.tab_panes(0);
                r.check(
                    "imported split has unique pane IDs and keeps its group",
                    a.tabs[0].group.as_deref() == Some("Remote")
                        && ids.len() == 2
                        && ids.contains(&a.tabs[0].focus)
                        && old.iter().all(|id| a.panes.contains_key(id) && !ids.contains(id)),
                );
                for id in &ids {
                    a.panes[id].write(b"echo after-%WT_DROP_STATE%\r");
                }
                ids
            })
            .unwrap();
            let mut intact = false;
            for _ in 0..40 {
                spin(100);
                intact = with_app_of(hwnd, |a| {
                    ids.len() == 2
                        && ids.iter().zip(["preserved", "second"]).all(|(id, val)| {
                            let text = screen_text(a, *id);
                            text.contains("before-transfer") && text.contains(&format!("after-{val}"))
                        })
                })
                .unwrap_or(false);
                if intact {
                    break;
                }
            }
            r.check("independent drop retains both screens and live shell variables", intact);
            with_app_of(hwnd, |a| {
                for id in &ids {
                    let rect = a.panes[id].rect;
                    let (x, y) = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
                    a.on_wheel(120, x, y);
                    let scrolled = a.panes[id].term.lock().unwrap().display_offset > 0;
                    a.on_wheel(-120, x, y);
                    r.check(
                        "imported pane retains scrollback and accepts the wheel",
                        scrolled && a.panes[id].term.lock().unwrap().display_offset == 0,
                    );
                }
            });
            with_app_of(hwnd, |a| a.close_tab(0));
        }
        for _ in 0..30 {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            spin(100);
        }
        r.check("source broker exits when transferred panes close", child.try_wait().ok().flatten().is_some_and(|s| s.success()));
        let _ = child.kill();
        let _ = child.wait();
    }

    send(WM_CLOSE, 0, 1);
    spin(300);
    let gone = crate::wnd::APP.with(|a| a.borrow().is_none());
    r.check("WM_CLOSE tears the app (and every PTY) down", gone);
    let n = r.checks;
    let mut s = r.lines.join("\n");
    s.push_str(&format!("\n\n{} checks, {} failed", n, r.failed));
    if r.failed > 0 {
        return Err(s);
    }
    Ok(s)
}

// ---------------------------------------------------------------------- memory test

fn mem() -> (f64, f64, f64) {
    use windows::Win32::System::ProcessStatus::*;
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        let _ = GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
    }
    let mb = |b: usize| b as f64 / 1048576.0;
    (mb(c.WorkingSetSize), mb(c.PrivateUsage), mb(c.PeakWorkingSetSize))
}

fn stage(name: &str) {
    spin(1500);
    let (ws, pv, pk) = mem();
    out!("{name:<44} WS {ws:7.1} MB   private {pv:7.1} MB   peak WS {pk:7.1} MB");
    // Let an external process sample the full process tree before the next stage.
    if std::env::var_os("WT_RS_BENCH_SAMPLE").is_some() {
        spin(150);
    }
}

// Close while the PTY worker threads are still alive. Waiting for thread-local
// destruction at process exit can leave the console server joining dead workers.
fn close_benchmark(hwnd: windows::Win32::Foundation::HWND) -> Result<(), String> {
    use windows::Win32::Foundation::LPARAM;
    unsafe {
        SendMessageW(hwnd, WM_CLOSE, None, Some(LPARAM(1)));
    }
    if crate::wnd::APP.with(|a| a.borrow().is_some()) {
        return Err("benchmark window did not close".into());
    }
    Ok(())
}

/// Never-shown window; opens tabs/panes and floods output, printing our own memory at each stage.
pub fn run_mem(flood_file: Option<String>, hold_ms: u64) -> Result<(), String> {
    crate::wnd::TEST_MODE.with(|t| t.set(true));
    let mut settings = Settings::default();
    settings.finalize();
    let cli = crate::wnd::Cli { profile: Some("Command Prompt".into()), cols: Some(120), rows: Some(30), ..Default::default() };
    let hwnd = crate::wnd::init(cli, false, (settings, vec![])).ok_or("init failed")?;
    out!("pid {}  bundled OpenConsole: {}", std::process::id(), wt_conpty::using_bundled_conpty());
    stage("1 tab, idle (cmd.exe)");
    if std::env::var_os("WT_RS_BENCH_MIXED").is_some() {
        crate::wnd::with_app_of(hwnd, |app| -> Result<(), String> {
            let paint = |app: &mut App, n| app.bench_frames(n).ok_or_else(|| "paint failed".to_string());
            let frame = paint(app, 3)?;
            out!("first paint: {frame:?} private {:.2}", mem().1);
            let term = app.focus_pane().unwrap().term.clone();
            app.run_action(Action::Find);
            let count = std::env::var("WT_RS_BENCH_BATCHES").ok().and_then(|x| x.parse::<usize>().ok()).unwrap_or(10);
            let mut total = Duration::ZERO;
            for batch in 0..count {
                {
                    let mut t = term.lock().unwrap();
                    for i in 0..25000 {
                        let n = batch * 25000 + i;
                        let line = match i % 4 {
                            0 => format!("\x1b[32mINFO\x1b[0m job {n:08} starting worker /path/to/project\r\n"),
                            1 => format!("INFO job {n:08} \x1b]8;;https://example.org/{n}\x1b\\build\x1b]8;;\x1b\\\r\n"),
                            2 => format!("INFO job {n:08} \u{6f22}\u{5b57} \u{1f680} e\u{301} ready\r\n"),
                            _ => format!("INFO job {n:08} {}\r\n", "abcdef0123456789".repeat(5)),
                        };
                        t.advance(line.as_bytes());
                    }
                }
                let start = Instant::now();
                let p = app.focus_pane_mut().unwrap();
                p.find.as_mut().unwrap().query = "info".into();
                p.refresh_find();
                let elapsed = start.elapsed();
                total += elapsed;
                let hits = p.find.as_ref().unwrap().matches.len();
                if hits != 20000 {
                    return Err(format!("expected 20000 hits, got {hits}"));
                }
                let (draw, present) = paint(app, 4)?;
                out!(
                    "mixed batch {batch} search {:.3} draw {draw:.3} present {present:.3} private {:.2}",
                    elapsed.as_secs_f64() * 1000.0,
                    mem().1
                );
            }
            out!("search total {} ms", total.as_millis());
            Ok(())
        })
        .ok_or("missing window")??;
        stage("mixed full history");
        return close_benchmark(hwnd);
    }
    if std::env::var_os("WT_RS_BENCH_WINDOWS").is_some() {
        use crate::wnd::{init, with_app_of};
        use windows::Win32::Foundation::LPARAM;
        let paint = |h| with_app_of(h, |app| app.bench_frames(4)).flatten().ok_or("paint failed");
        for cycle in 1..=3 {
            let mut windows = vec![hwnd];
            paint(hwnd)?;
            crate::memtrim::touch();
            stage(&format!("cycle {cycle}: one painted window"));
            for _ in 1..8 {
                let mut settings = Settings::default();
                settings.finalize();
                let cli = crate::wnd::Cli { profile: Some("Command Prompt".into()), cols: Some(120), rows: Some(30), ..Default::default() };
                let other = init(cli, false, (settings, vec![])).ok_or("window creation failed")?;
                windows.push(other);
                crate::memtrim::touch();
                paint(other)?;
            }
            stage(&format!("cycle {cycle}: eight painted windows"));
            if cycle == 1 {
                spin(9000);
                stage("eight dormant windows");
                let start = std::time::Instant::now();
                for &h in &windows {
                    paint(h)?;
                }
                out!("resume all: {} ms", start.elapsed().as_millis());
                stage("eight resumed windows");
            }
            for &h in &windows[1..] {
                unsafe {
                    SendMessageW(h, WM_CLOSE, None, Some(LPARAM(1)));
                }
            }
            if crate::wnd::windows().len() != 1 {
                return Err("extra windows did not close".into());
            }
            stage(&format!("cycle {cycle}: closed seven"));
        }
        return close_benchmark(hwnd);
    }
    let act = |f: &dyn Fn(&mut App)| {
        crate::wnd::APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                f(app);
            }
        });
    };
    for _ in 0..3 {
        act(&|a| a.new_tab(Some("Command Prompt"), None, None));
    }
    stage("4 tabs, idle");
    for _ in 0..4 {
        act(&|a| a.run_action(Action::SplitPane { direction: SplitDirection::Right, profile: Some("Command Prompt".into()) }));
    }
    stage("4 tabs + 4 extra panes (8 shells)");
    if let Some(f) = flood_file {
        act(&|a| a.send_input(format!("type \"{f}\"\r").as_bytes()));
        spin(6000);
        stage("flood: ~100k lines into one pane");
        act(&|a| a.send_input(format!("type \"{f}\"\r").as_bytes()));
        spin(6000);
        stage("flood again (history capped at 20k rows)");
        let sb = crate::wnd::APP
            .with(|a| a.borrow().as_ref().and_then(|x| x.focus_pane().map(|p| p.term.lock().unwrap().scrollback_len())).unwrap_or(0));
        out!("   scrollback rows held in that pane: {sb}");
    }
    out!("holding {hold_ms} ms for external child-process sampling");
    spin(hold_ms);
    close_benchmark(hwnd)
}

/// Hidden window full of coloured text: how long does one frame take to build and to present?
pub fn run_framebench() -> Result<(), String> {
    crate::wnd::TEST_MODE.with(|t| t.set(true));
    let mut settings = Settings::default();
    settings.finalize();
    let cli = crate::wnd::Cli { profile: Some("Command Prompt".into()), cols: Some(240), rows: Some(60), ..Default::default() };
    let hwnd = crate::wnd::init(cli, false, (settings, vec![])).ok_or("init failed")?;
    spin(800);
    stage("before the first paint");
    type Scene = Box<dyn Fn(usize, usize) -> (u8, u8, u8, char)>;
    const UNI: [char; 24] = [
        '漢', '字', 'か', 'な', 'カ', '한', '국', '✓', '★', '→', 'λ', 'π', 'Ω', 'é', 'ï', '👍', '🚀', '🎉', '中', '文', '─', '│', '┌', '┐',
    ];
    const CJK: [char; 8] = ['漢', '字', 'か', 'な', 'カ', '한', '국', '中'];
    const EMOJI: [char; 3] = ['👍', '🚀', '🎉'];
    const ACC: [char; 6] = ['é', 'ï', 'λ', 'π', 'Ω', '★'];
    let scenes: [(&str, Scene); 7] = [
        ("CJK only", Box::new(|x, y| (204, 204, 204, if x % 2 == 1 { ' ' } else { CJK[(x / 2 + y) % CJK.len()] }))),
        ("emoji only", Box::new(|x, y| (204, 204, 204, if x % 2 == 1 { ' ' } else { EMOJI[(x / 2 + y) % EMOJI.len()] }))),
        ("accents/greek only (narrow non-ASCII)", Box::new(|x, y| (204, 204, 204, ACC[(x + y) % ACC.len()]))),
        (
            "CJK, emoji, accents (the unicode workload)",
            Box::new(|x, y| (204, 204, 204, if x % 2 == 1 { ' ' } else { UNI[(x / 2 + y) % UNI.len()] })),
        ),
        (
            "plain text, one colour",
            Box::new(|x, y| (204, 204, 204, if (x + y * 7) % 9 == 0 { ' ' } else { (b'a' + ((x * 5 + y) % 26) as u8) as char })),
        ),
        (
            "words in 6 colours (typical syntax highlighting)",
            Box::new(|x, y| {
                (
                    ((x / 7 + y) % 6) as u8 * 40 + 15,
                    180,
                    255 - ((x / 7) % 6) as u8 * 30,
                    if x % 7 == 6 { ' ' } else { (b'a' + ((x * 3 + y) % 26) as u8) as char },
                )
            }),
        ),
        (
            "worst case: every cell its own colours",
            Box::new(|x, y| ((x * 7 % 256) as u8, (y * 13 % 256) as u8, 200, (b'A' + ((x + y) % 26) as u8) as char)),
        ),
    ];
    for (name, f) in scenes {
        let mut s = String::from("[2J[H");
        for y in 0..60 {
            for x in 0..240 {
                let (r, g, b, ch) = f(x, y);
                s.push_str(&format!("[38;2;{r};{g};{b}m{ch}"));
            }
            s.push_str(
                "[0m
",
            );
        }
        crate::wnd::APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                if let Some(p) = app.focus_pane() {
                    p.term.lock().unwrap().advance(s.as_bytes());
                }
            }
        });
        let mut rep = None;
        crate::wnd::APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                // warm up, then size the sample to the scene's cost so slow scenes still finish quickly
                let probe = app.bench_frames(3);
                let n = match probe {
                    Some((d, _)) if d > 50.0 => 5,
                    Some((d, _)) if d > 5.0 => 40,
                    _ => 300,
                };
                rep = app.bench_frames(n);
            }
        });
        match rep {
            Some((d, p)) => out!("{name:<52} build {d:6.3} ms  present {p:5.3} ms  CPU ceiling {:5.0} fps", 1000.0 / d),
            None => out!("no render target"),
        }
    }
    stage("after 300+ full-screen paints");
    crate::memtrim::touch();
    let hold: u64 = std::env::var("WT_BENCH_HOLD_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(9000);
    spin(hold);
    stage("after sitting idle");
    crate::wnd::APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            out!("target released: {}", app.target.is_none());
            if app.bench_frames(3).is_none() {
                return Err("cannot restore the rendering target");
            }
        }
        Ok(())
    })?;
    stage("after resuming paint");
    out!("(budget for 360 fps is 2.78 ms per frame, 240x60 = 14,400 cells)");
    close_benchmark(hwnd)
}
