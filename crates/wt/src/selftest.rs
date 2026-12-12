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
    app.width = 1100.0;
    app.height = 640.0;
    let cmd_profile = app.settings.profiles.iter().find(|p| p.name == "Command Prompt").map(|p| p.guid.clone());
    r.check("detected at least one profile", !app.settings.profiles.is_empty());
    r.check("command prompt profile exists", cmd_profile.is_some());

    // --- tab 1 with a split
    app.new_tab(cmd_profile.as_deref(), None, None);
    r.check("first tab created", app.tabs.len() == 1 && app.panes.len() == 1);
    let p1 = app.tabs[0].focus;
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
        for w in windows().into_iter().skip(1) {
            sendto(w, WM_CLOSE, 0, 1);
        }
        spin(400);
        r.check("the extra windows close; the first is still there", windows() == vec![hwnd]);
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
