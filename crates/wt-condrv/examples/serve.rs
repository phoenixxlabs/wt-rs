//! Runs a command on our own console server, with wt-term as the screen. Prints the final screen.
//!   serve <seconds> <input-bytes-with-\r-escapes|-> <command line...>
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use wt_condrv::*;
use wt_term::{Terminal, Theme};

/// Quote one argument the way CommandLineToArgvW expects.
fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in a.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let secs: u64 = args[0].parse().unwrap();
    let input = args[1].replace("\\r", "\r").replace("\\x03", "\x03").replace("\\e", "\x1b");
    let cmdline = args[2..].iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
    let cols: usize = std::env::var("WT_SERVE_COLS").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
    let rows: usize = std::env::var("WT_SERVE_ROWS").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
    let term = Arc::new(Mutex::new(Terminal::new(rows, cols, 1000, Theme::default())));
    let server = ConsoleServer::start(Arc::new(TermHost::new(term.clone(), |_| {}, || {}))).expect("server");
    unsafe {
        let mut size = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut buf = vec![0u8; size];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr() as *mut c_void);
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size).unwrap();
        UpdateProcThreadAttribute(
            list,
            0,
            0x20016,
            Some(server.pseudoconsole_attribute()),
            std::mem::size_of::<*const c_void>(),
            None,
            None,
        )
        .unwrap();
        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.lpAttributeList = list;
        if std::env::var_os("WT_NO_STDFLAG").is_none() {
            si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
            si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
            si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        }
        let mut cmd: Vec<u16> = cmdline.encode_utf16().chain(std::iter::once(0)).collect();
        let mut pi = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT,
            None,
            PCWSTR::null(),
            &si.StartupInfo,
            &mut pi,
        )
        .expect("CreateProcess");
        let start = std::time::Instant::now();
        let mut sent = false;
        loop {
            if WaitForSingleObject(pi.hProcess, 100) == WAIT_OBJECT_0 {
                println!("-- child exited");
                break;
            }
            if !sent && input != "-" && start.elapsed().as_millis() > 800 {
                // type the input in chunks, like a human would
                for chunk in input.split_inclusive('\r') {
                    server.write_input(chunk.as_bytes());
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                sent = true;
            }
            if start.elapsed().as_secs() >= secs {
                println!("-- timeout, killing child");
                let _ = TerminateProcess(pi.hProcess, 1);
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let t = term.lock().unwrap();
    if let Ok(path) = std::env::var("WT_SERVE_OUT") {
        let mut out = String::new();
        for y in 0..t.rows {
            let r = t.view_row(y);
            let s = t.row_text(&r, 0, r.cells.len() - 1);
            let s = s.trim_end();
            if !s.is_empty() {
                out.push_str(s);
                out.push('\n');
            }
        }
        let _ = std::fs::write(path, out);
    }
    println!("---- screen ({}x{}) cursor ({},{})", t.cols, t.rows, t.cx, t.cy);
    for y in 0..t.rows {
        let r = t.view_row(y);
        let s = t.row_text(&r, 0, r.cells.len() - 1);
        let s = s.trim_end();
        if !s.is_empty() {
            println!("{s}");
        }
    }
}
