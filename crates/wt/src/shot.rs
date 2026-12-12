//! Offscreen rendering: run a command in a ConPTY, render the result to a PNG.
//! Used for verification (no window is ever shown).

use crate::render::*;
use crate::util::theme_from_scheme;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use wt_conpty::{Pty, SpawnOptions};
use wt_term::*;

pub struct ShotArgs {
    pub out: String,
    pub cols: usize,
    pub rows: usize,
    pub cmdline: String,
    pub wait_ms: u64,
    pub scheme: String,
    pub font: String,
    pub ligatures: bool,
    pub size_pt: f32,
    pub input: Option<String>,
    pub scroll_up: usize,
}

pub fn run(a: ShotArgs) -> Result<(), String> {
    let (settings, _) = wt_config::Settings::load();
    let scheme = settings.scheme(&a.scheme);
    let theme = theme_from_scheme(&scheme);
    let dpi = 96.0;
    let spec = FontSpec { face: a.font.clone(), size_pt: a.size_pt, bold_weight: false, line_height: 1.0, ligatures: a.ligatures };
    let renderer = Renderer::new(dpi, &spec).map_err(|e| e.to_string())?;

    let term = Arc::new(Mutex::new(Terminal::new(a.rows, a.cols, 5000, theme)));
    let writer: Arc<Mutex<Option<wt_conpty::PtyWriter>>> = Arc::new(Mutex::new(None));
    let (done_tx, done_rx) = std::sync::mpsc::channel::<u32>();
    let t2 = term.clone();
    let w2 = writer.clone();
    let pty = Pty::spawn(
        SpawnOptions {
            command_line: &a.cmdline,
            cwd: None,
            env: &[("TERM_PROGRAM".into(), "wt-rs".into()), ("COLORTERM".into(), "truecolor".into())],
            rows: a.rows as u16,
            cols: a.cols as u16,
            native_host: None,
        },
        move |bytes| {
            let mut t = t2.lock().unwrap();
            t.advance(bytes);
            let resp = t.take_responses();
            drop(t);
            if !resp.is_empty() {
                if let Some(w) = w2.lock().unwrap().as_ref() {
                    w.write(&resp);
                }
            }
        },
        move |code| {
            let _ = done_tx.send(code);
        },
    )
    .map_err(|e| e.to_string())?;
    *writer.lock().unwrap() = Some(pty.writer());
    if let Some(inp) = &a.input {
        std::thread::sleep(Duration::from_millis(600));
        pty.write(inp.replace("\\r", "\r").replace("\\n", "\n").as_bytes());
    }

    let deadline = Instant::now() + Duration::from_millis(a.wait_ms);
    while Instant::now() < deadline {
        if done_rx.recv_timeout(Duration::from_millis(50)).is_ok() {
            std::thread::sleep(Duration::from_millis(150));
            break;
        }
    }
    drop(pty);

    let pad = 8.0f32;
    let m = &renderer.metrics;
    let width = (a.cols as f32 * m.cell_w + pad * 2.0).ceil() as u32;
    let height = (a.rows as f32 * m.cell_h + pad * 2.0).ceil() as u32;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        let bitmap = wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad).map_err(|e| e.to_string())?;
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
        let rt: ID2D1RenderTarget = renderer.d2d.CreateWicBitmapRenderTarget(&bitmap, &props).map_err(|e| e.to_string())?;
        let target = Target::new(rt.clone()).map_err(|e| e.to_string())?;
        rt.BeginDraw();
        {
            let mut t = term.lock().unwrap();
            t.scroll_view(a.scroll_up as isize);
            let opts = DrawOpts {
                bg_image: None,
                bg_fit: ("", ""),
                selection: None,
                matches: &[],
                current_match: None,
                hover: None,
                focused: true,
                cursor_on: true,
                text_blink_on: true,
                link_underline: false,
                scrollbar_hot: false,
            };
            renderer.draw_terminal(&target, &t, Rect::new(0.0, 0.0, width as f32, height as f32), pad, &opts);
        }
        rt.EndDraw(None, None).map_err(|e| e.to_string())?;

        // Encode PNG.
        let stream = wic.CreateStream().map_err(|e| e.to_string())?;
        let wpath: Vec<u16> = a.out.encode_utf16().chain(std::iter::once(0)).collect();
        stream.InitializeFromFilename(PCWSTR(wpath.as_ptr()), GENERIC_WRITE.0).map_err(|e| e.to_string())?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).map_err(|e| e.to_string())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache).map_err(|e| e.to_string())?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut()).map_err(|e| e.to_string())?;
        let frame = frame.ok_or("no frame")?;
        frame.Initialize(None).map_err(|e| e.to_string())?;
        frame.SetSize(width, height).map_err(|e| e.to_string())?;
        let mut fmt = GUID_WICPixelFormat32bppPBGRA;
        frame.SetPixelFormat(&mut fmt).map_err(|e| e.to_string())?;
        frame.WriteSource(&bitmap, std::ptr::null()).map_err(|e| e.to_string())?;
        frame.Commit().map_err(|e| e.to_string())?;
        enc.Commit().map_err(|e| e.to_string())?;
        let _ = rt.cast::<ID2D1RenderTarget>();
    }
    Ok(())
}
