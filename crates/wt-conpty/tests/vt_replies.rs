//! A VT query is answered while the native server is dispatching a write.
//! Exercise the real Windows client/server path with a bounded wait.
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use windows::Win32::System::Console::*;
use wt_conpty::{Pty, SpawnOptions, TermHost};
use wt_term::{Terminal, Theme};

#[test]
fn query_client() {
    if std::env::var_os("WT_TEST_VT_QUERY").is_none() {
        return;
    }
    unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE).unwrap();
        let output = GetStdHandle(STD_OUTPUT_HANDLE).unwrap();
        SetConsoleMode(input, ENABLE_VIRTUAL_TERMINAL_INPUT).unwrap();
        SetConsoleMode(output, ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING).unwrap();
        let query: Vec<u16> = "\x1b[4;9H\x1b[6n".encode_utf16().collect();
        for _ in 0..32 {
            WriteConsoleW(output, &query, None, None).unwrap();
            let mut answer = [0u16; 6];
            let mut got = 0;
            while got < answer.len() {
                let mut n = 0;
                ReadConsoleW(input, answer[got..].as_mut_ptr().cast(), (answer.len() - got) as u32, &mut n, None).unwrap();
                assert_ne!(n, 0);
                got += n as usize;
            }
            assert_eq!(String::from_utf16_lossy(&answer), "\x1b[4;9R");
        }
    }
}

#[test]
fn replies_do_not_reenter_native_input_lock() {
    let term = Arc::new(Mutex::new(Terminal::new(24, 80, 0, Theme::default())));
    let host = Arc::new(TermHost::for_server(term.clone(), || {}));
    let command = format!("\"{}\" --exact query_client --nocapture", std::env::current_exe().unwrap().display());
    let (tx, rx) = mpsc::channel();
    let pty = Pty::spawn(
        SpawnOptions {
            command_line: &command,
            cwd: None,
            env: &[("WT_TEST_VT_QUERY".into(), "1".into())],
            rows: 24,
            cols: 80,
            native_host: Some(host),
        },
        |_| {},
        move |code| {
            let _ = tx.send(code);
        },
    )
    .unwrap();
    let result = rx.recv_timeout(Duration::from_secs(8));
    if result.is_err() {
        pty.kill();
        std::mem::forget(pty);
    }
    assert_eq!(result, Ok(0));
    assert!(term.lock().unwrap().cy > 0, "native host did not receive client output");
}
