//! A console program with a second screen buffer, run on the OS pseudoconsole and on our own
//! console server. What the terminal shows after every phase has to be the same, and the
//! program's own checks (it reads both buffers back through the API) must all pass.
//! Headless: no window is created.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wt_conpty::{Pty, SpawnOptions, TermHost};
use wt_term::{Color, Terminal, Theme};

static SERIAL: Mutex<()> = Mutex::new(());

#[derive(Debug, PartialEq, Clone)]
struct Snap {
    lines: Vec<String>,
    /// Colours of the cell at column 2, row 3 (where phase 3 writes coloured text).
    colour_cell: (Color, Color),
}

fn example_exe() -> PathBuf {
    let me = std::env::current_exe().unwrap();
    // Cargo can nest test binaries under build/<crate>/<hash>/out.
    // Examples still live directly under the profile directory.
    let profile =
        me.ancestors().find(|p| p.ends_with("release") || p.ends_with("debug")).unwrap_or_else(|| me.parent().unwrap().parent().unwrap());
    let exe = profile.join("examples").join("altbuf.exe");
    if !exe.exists() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let mut build = std::process::Command::new(cargo);
        build.args(["build", "--locked", "-p", "wt-conpty", "--example", "altbuf"]);
        if profile.ends_with("release") {
            build.arg("--release");
        }
        let ok = build.status().is_ok_and(|s| s.success());
        assert!(ok && exe.exists(), "could not build the altbuf example at {exe:?}");
    }
    exe
}

fn snapshot(t: &Terminal) -> Snap {
    let mut lines = Vec::new();
    for y in 0..t.rows {
        let s: String = t
            .grid()
            .row(y)
            .cells
            .iter()
            .filter(|c| !c.style.attrs.has(wt_term::Attrs::SPACER))
            .map(|c| if c.ch == '\0' { ' ' } else { c.ch })
            .collect();
        lines.push(s.trim_end().to_string());
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let c = t.grid().row(3).cells[2];
    Snap { lines, colour_cell: (c.style.fg, c.style.bg) }
}

/// Run the client, press a key to move it to the next phase, snapshot the terminal in between.
fn phases(native: bool) -> (Vec<Snap>, Vec<bool>) {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (rows, cols) = (8usize, 70usize);
    let term = Arc::new(Mutex::new(Terminal::new(rows, cols, 200, Theme::default())));
    let slot: Arc<Mutex<Option<wt_conpty::PtyWriter>>> = Arc::new(Mutex::new(None));
    let host: Option<Arc<dyn wt_conpty::ConsoleHost>> = if native {
        let s2 = slot.clone();
        Some(Arc::new(TermHost::new(
            term.clone(),
            move |resp| {
                if let Some(w) = s2.lock().unwrap().as_ref() {
                    w.write_response(resp);
                }
            },
            || {},
        )))
    } else {
        None
    };
    let t2 = term.clone();
    let s3 = slot.clone();
    let cmd = format!("\"{}\"", example_exe().display());
    let pty = Pty::spawn(
        SpawnOptions { command_line: &cmd, cwd: Some("C:\\Windows"), env: &[], rows: rows as u16, cols: cols as u16, native_host: host },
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
        |_| {},
    )
    .expect("spawn");
    *slot.lock().unwrap() = Some(pty.writer());

    let mut snaps = Vec::new();
    let mut alt = Vec::new();
    std::thread::sleep(Duration::from_millis(1500));
    for _ in 0..4 {
        {
            let t = term.lock().unwrap();
            snaps.push(snapshot(&t));
            alt.push(t.in_alt);
        }
        pty.write(b"k");
        std::thread::sleep(Duration::from_millis(900));
    }
    pty.kill();
    std::thread::sleep(Duration::from_millis(100));
    (snaps, alt)
}

#[test]
fn a_second_screen_buffer_behaves_like_conhost() {
    let (os, _) = phases(false);
    let (mine, alt) = phases(true);

    // Phase 1: only the primary buffer.
    assert_eq!(mine[0].lines, vec!["PRIMARY-ONE"], "phase 1");
    // Phase 2: the new buffer is shown, on the terminal's alternate screen.
    assert_eq!(mine[1].lines, vec!["SECOND-HIDDEN"], "phase 2");
    assert!(alt[1] && alt[2], "the extra buffer is shown on the alternate screen");
    // Phase 3: the write to the primary buffer is not visible; the coloured text is.
    assert_eq!(mine[2].lines.len(), 4, "{:?}", mine[2].lines);
    assert_eq!(mine[2].lines[0], "SECOND-HIDDEN");
    assert_eq!(mine[2].lines[3], "  colour");
    // Phase 4: back on the primary buffer, which kept the write that happened while it was hidden.
    assert!(!alt[3], "the primary screen is back");
    assert_eq!(mine[3].lines[0], "PRIMARY-ONE");
    assert_eq!(mine[3].lines[1], "PRIMARY-WHILE-HIDDEN");
    let results = mine[3].lines.get(2).cloned().unwrap_or_default();
    assert!(results.starts_with("RESULTS ") && !results.contains("FAIL"), "client checks: {:?}", mine[3].lines);

    // The OS pseudoconsole shows the same thing at every phase (it does not use the alternate
    // screen, but what is visible is identical).
    for i in 0..4 {
        assert_eq!(os[i].lines, mine[i].lines, "phase {} differs\nOS:     {:?}\nnative: {:?}", i + 1, os[i].lines, mine[i].lines);
    }
    assert_eq!(os[2].colour_cell, mine[2].colour_cell, "colour of the text in the second buffer");
}
