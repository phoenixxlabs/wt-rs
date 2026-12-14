// Optional end-to-end check using the sibling wrapper's isolated interactive fixture.
use std::{
    sync::{Arc, Mutex},
    thread::sleep,
    time::{Duration, Instant},
};
use wt_conpty::{Pty, SpawnOptions, TermHost};
use wt_term::{Terminal, Theme};
#[test]
#[ignore = "requires XMAS_EXE and XMAS_FIXTURE pointing at the xmas terminal integration test"]
fn wrapper_size_and_wheel() {
    run("fixture");
}

#[test]
#[ignore = "requires XMAS_EXE and XMAS_FIXTURE pointing at the xmas terminal integration test"]
fn wrapper_local_history() {
    run("history_fixture");
}

fn run(fixture: &str) {
    let tmp = std::env::temp_dir().join(format!("wt-xmas-{fixture}-{}", std::process::id()));
    std::fs::create_dir(&tmp).unwrap();
    let term = Arc::new(Mutex::new(Terminal::new(30, 100, 100, Theme::default())));
    let host = Arc::new(TermHost::for_server(term.clone(), || {}));
    let command = format!(
        "\"{}\" --safe --claude --xmas-no-settings --max -- --exact {fixture} --ignored --nocapture",
        std::env::var("XMAS_EXE").unwrap()
    );
    let env = [
        ("XMAS_HOME".into(), tmp.display().to_string()),
        ("CLAUDE_CONFIG_DIR".into(), tmp.display().to_string()),
        ("XMAS_NO_UPDATE_CHECK".into(), "1".into()),
        ("XMAS_CLAUDE_BIN".into(), std::env::var("XMAS_FIXTURE").unwrap()),
    ];
    let pty = Pty::spawn(
        SpawnOptions { command_line: &command, cwd: None, env: &env, rows: 30, cols: 100, native_host: Some(host) },
        |_| {},
        |_| {},
    )
    .unwrap();
    let wait = |needle: &str, absent: Option<&str>| {
        let end = Instant::now() + Duration::from_secs(6);
        loop {
            sleep(Duration::from_millis(50));
            let t = term.lock().unwrap();
            let lines = (0..t.rows).map(|y| t.row_text(&t.view_row(y), 0, t.cols - 1)).collect::<Vec<_>>();
            if lines.iter().any(|s| s.contains(needle)) && absent.is_none_or(|v| !lines.iter().any(|s| s.contains(v))) {
                assert!(lines[0].contains("Merry Christmas"));
                eprintln!("{fixture}: row 0 contains Merry Christmas, found {needle}, excluded {absent:?}");
                assert_ne!(t.modes.mouse, wt_term::term::MouseMode::None);
                assert_eq!(t.modes.mouse_enc, wt_term::term::MouseEncoding::Sgr);
                break;
            }
            assert!(Instant::now() < end, "missing {needle}, {:?} {:?}", t.modes.mouse, &lines[..5]);
        }
    };
    if fixture == "history_fixture" {
        wait("history-080", Some("history-049"));
        pty.write(b"\x1b[<64;5;8M");
        wait("history-077", Some("history-080"));
        pty.write(b"\x1b[<65;5;8M");
        wait("history-080", Some("history-049"));
    } else {
        wait("size 100x29", None);
        pty.write(b"\x1b[<64;5;8M");
        wait("<64;5;7M", None);
        term.lock().unwrap().resize(19, 78);
        pty.resize(19, 78);
        sleep(Duration::from_millis(450));
        pty.write(b"\x1b[<65;4;7M");
        wait("size 78x18", None);
        wait("<65;4;6M", None);
    }
    pty.write(b"!");
    sleep(Duration::from_millis(250));
    drop(pty);
    let _ = std::fs::remove_dir(tmp);
}
