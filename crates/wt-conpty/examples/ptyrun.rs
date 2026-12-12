//! Run a command headless on the OS pseudoconsole or on our own console server.
//!   ptyrun <os|native> <max-seconds> <command line...>
//! The screen is not shown; use it for programs that report to a file.
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wt_conpty::{Pty, SpawnOptions, TermHost};
use wt_term::{Terminal, Theme};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let native = args[0] == "native";
    let secs: u64 = args[1].parse().unwrap();
    let cmd = args[2..].join(" ");
    let term = Arc::new(Mutex::new(Terminal::new(30, 100, 100, Theme::default())));
    let slot: Arc<Mutex<Option<wt_conpty::PtyWriter>>> = Arc::new(Mutex::new(None));
    let host: Option<Arc<dyn wt_conpty::ConsoleHost>> = if native {
        let s2 = slot.clone();
        Some(Arc::new(TermHost::new(
            term.clone(),
            move |r| {
                if let Some(w) = s2.lock().unwrap().as_ref() {
                    w.write_response(r);
                }
            },
            || {},
        )))
    } else {
        None
    };
    let (tx, rx) = channel();
    let (t2, s3) = (term.clone(), slot.clone());
    let pty = Pty::spawn(
        SpawnOptions { command_line: &cmd, cwd: None, env: &[], rows: 30, cols: 100, native_host: host },
        move |bytes| {
            let resp = {
                let mut t = t2.lock().unwrap();
                t.advance(bytes);
                t.take_responses()
            };
            if !resp.is_empty() {
                if let Some(w) = s3.lock().unwrap().as_ref() {
                    w.write(&resp);
                }
            }
        },
        move |code| {
            let _ = tx.send(code);
        },
    )
    .expect("spawn");
    *slot.lock().unwrap() = Some(pty.writer());
    match rx.recv_timeout(Duration::from_secs(secs)) {
        Ok(code) => println!("exited with {code}"),
        Err(_) => {
            println!("timed out after {secs}s");
            pty.kill();
        }
    }
    std::thread::sleep(Duration::from_millis(200));
}
