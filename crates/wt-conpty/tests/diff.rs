//! Differential tests: the same program, the same keystrokes, once on the OS pseudoconsole
//! (conhost) and once on our own console server. The resulting screens must be identical.
//! Everything is headless: no window is ever created.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use wt_conpty::{Pty, SpawnOptions, TermHost};
use wt_term::{Attrs, Terminal, Theme};

static SERIAL: Mutex<()> = Mutex::new(());

#[derive(Debug, PartialEq, Clone)]
pub struct Shot {
    pub lines: Vec<String>,
    /// Per row, a run-length list of the colours and text attributes of its cells.
    pub styles: Vec<String>,
    pub cursor: (usize, usize),
}

impl std::fmt::Display for Shot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, l) in self.lines.iter().enumerate() {
            writeln!(f, "{i:2}|{l}")?;
        }
        write!(f, "cursor {:?}", self.cursor)
    }
}

pub enum Step {
    Send(&'static str),
    Wait(u64),
    /// Wait (up to 30 s) until this text is on the screen, then give the program a moment to settle.
    /// Slow-starting programs such as PowerShell 7 take a varying time under load; a fixed sleep is flaky.
    WaitText(&'static str),
    Resize(u16, u16),
    /// Ctrl+Break, as wt sends it.
    Break,
    /// Wait until at least n screen lines contain the text (e.g. n prompts = n-1 commands finished).
    WaitCount(&'static str, usize),
}
use Step::*;

fn color_name(c: wt_term::Color) -> String {
    match c {
        wt_term::Color::Default => "-".into(),
        wt_term::Color::Indexed(i) => format!("{i}"),
        wt_term::Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

fn snapshot(t: &Terminal) -> Shot {
    let visible = Attrs::BOLD | Attrs::DIM | Attrs::UNDERLINE | Attrs::BLINK | Attrs::INVERSE | Attrs::HIDDEN | Attrs::STRIKE;
    let mut lines = Vec::new();
    let mut styles = Vec::new();
    for y in 0..t.rows {
        let r = t.grid().row(y);
        let s: String =
            r.cells.iter().filter(|c| !c.style.attrs.has(Attrs::SPACER)).map(|c| if c.ch == '\0' { ' ' } else { c.ch }).collect();
        lines.push(s.trim_end().to_string());
        // Only the part of the row that holds something is compared; the blank tail is erased
        // to the default colours by both implementations.
        let used =
            r.cells.iter().rposition(|c| (c.ch != ' ' && c.ch != '\0') || c.style.bg != wt_term::Color::Default).map_or(0, |i| i + 1);
        let mut sig = String::new();
        let mut run: Option<(String, usize)> = None;
        for c in &r.cells[..used] {
            // The foreground of a plain blank is invisible, and the OS renderer picks whatever
            // is cheapest for it, so it is not part of the comparison.
            let blank = (c.ch == ' ' || c.ch == '\0') && c.style.attrs.0 & (Attrs::UNDERLINE | Attrs::STRIKE | Attrs::INVERSE) == 0;
            let fg = if blank { "*".to_string() } else { color_name(c.style.fg) };
            let one = format!("{}/{}/{:x}", fg, color_name(c.style.bg), c.style.attrs.0 & visible);
            match &mut run {
                Some((k, n)) if *k == one => *n += 1,
                _ => {
                    if let Some((k, n)) = run.take() {
                        sig.push_str(&format!("{n}x[{k}] "));
                    }
                    run = Some((one, 1));
                }
            }
        }
        if let Some((k, n)) = run {
            sig.push_str(&format!("{n}x[{k}]"));
        }
        styles.push(sig);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
        styles.pop();
    }
    Shot { lines, styles, cursor: (t.cx, t.cy) }
}

pub fn run(native: bool, cols: usize, rows: usize, cmd: &str, steps: &[Step]) -> Shot {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let term = Arc::new(Mutex::new(Terminal::new(rows, cols, 200, Theme::default())));
    // cmd-rs without /D: no welcome (it shows the time), and its history is kept nowhere
    let env = vec![
        ("PROMPT".to_string(), "$P$G".to_string()),
        ("CMDRS_WELCOME".to_string(), "0".to_string()),
        ("CMDRS_HISTFILE".to_string(), "NUL".to_string()),
    ];
    let t2 = term.clone();
    let slot: Arc<Mutex<Option<wt_conpty::PtyWriter>>> = Arc::new(Mutex::new(None));
    let native_host: Option<Arc<dyn wt_conpty::ConsoleHost>> =
        if native { Some(Arc::new(TermHost::for_server(term.clone(), || {}))) } else { None };
    let s3 = slot.clone();
    let pty = Pty::spawn(
        SpawnOptions { command_line: cmd, cwd: Some("C:\\Windows"), env: &env, rows: rows as u16, cols: cols as u16, native_host },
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
    std::thread::sleep(Duration::from_millis(1200));
    for s in steps {
        match s {
            Send(t) => {
                pty.write(t.as_bytes());
                std::thread::sleep(Duration::from_millis(200));
            }
            Wait(ms) => std::thread::sleep(Duration::from_millis(*ms)),
            WaitText(want) => {
                let t0 = std::time::Instant::now();
                loop {
                    if snapshot(&term.lock().unwrap()).lines.iter().any(|l| l.contains(want)) {
                        break;
                    }
                    assert!(t0.elapsed() < Duration::from_secs(30), "never saw {want:?} on the screen");
                    std::thread::sleep(Duration::from_millis(50));
                }
                std::thread::sleep(Duration::from_millis(400));
            }
            WaitCount(want, n) => {
                let t0 = std::time::Instant::now();
                loop {
                    if snapshot(&term.lock().unwrap()).lines.iter().filter(|l| l.contains(want)).count() >= *n {
                        break;
                    }
                    assert!(t0.elapsed() < Duration::from_secs(30), "never saw {n} lines with {want:?}");
                    std::thread::sleep(Duration::from_millis(50));
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            Break => {
                pty.send_break();
                std::thread::sleep(Duration::from_millis(200));
            }
            Resize(c, r) => {
                // A terminal resizes (and reflows) its own screen first and then tells the console,
                // for the OS pseudoconsole as much as for ours.
                term.lock().unwrap().resize(*r as usize, *c as usize);
                pty.resize(*r, *c);
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    std::thread::sleep(Duration::from_millis(500));
    let shot = snapshot(&term.lock().unwrap());
    pty.kill();
    std::thread::sleep(Duration::from_millis(100));
    shot
}

/// Compare the OS pseudoconsole with ours: text, colours, and (optionally) the cursor.
fn compare(name: &str, cols: usize, rows: usize, steps: &[Step], check_cursor: bool) {
    let os = run(false, cols, rows, "cmd.exe /q /d /k", steps);
    let mine = run(true, cols, rows, "cmd.exe /q /d /k", steps);
    let mut bad = String::new();
    if os.lines != mine.lines {
        bad.push_str("text differs\n");
    }
    if os.styles != mine.styles {
        bad.push_str("colours differ\n");
        for (i, (a, b)) in os.styles.iter().zip(mine.styles.iter()).enumerate() {
            if a != b {
                bad.push_str(&format!("  row {i}\n    OS    : {a}\n    native: {b}\n"));
            }
        }
    }
    if check_cursor && os.cursor != mine.cursor {
        bad.push_str(&format!("cursor differs: OS {:?} native {:?}\n", os.cursor, mine.cursor));
    }
    if !bad.is_empty() {
        panic!("{name}: screens differ\n{bad}--- OS conhost ---\n{os}\n--- native ---\n{mine}\n");
    }
}

fn same(name: &str, cols: usize, rows: usize, steps: &[Step]) {
    compare(name, cols, rows, steps, true);
}

/// For popups: the cursor is hidden while a popup is up and the OS parks it wherever its renderer
/// happened to finish, so only what is drawn is compared.
fn same_drawing(name: &str, cols: usize, rows: usize, steps: &[Step]) {
    compare(name, cols, rows, steps, false);
}

#[test]
fn cmd_starts_at_first_prompt_without_diagnostics() {
    let shot = run(true, 80, 8, "cmd.exe /q /d /k", &[WaitText(r"C:\Windows>")]);
    assert_eq!(shot.lines, [r"C:\Windows>"]);
    assert_eq!(shot.cursor, (11, 0));
}

#[test]
fn echo_and_history_recall() {
    same("echo+up", 60, 12, &[Send("echo hello\r"), Send("echo second\r"), Send("\x1b[A\x1b[A"), Send("\r")]);
}

#[test]
fn editing_a_wrapped_line() {
    same(
        "wrapped",
        30,
        12,
        &[
            Send("echo aaaaaaaaaabbbbbbbbbbccccccccccddddddddddeeeeeeeeee"),
            Send("\x1b[H"),
            Send("XYZ"),
            Send("\x1b[3~"),
            Send("\x1b[F"),
            Send("\x7f\x7f\x7f"),
            Send("\x1b[D\x1b[D\x1b[D"),
            Send("--"),
        ],
    );
}

#[test]
fn line_filling_the_screen_width_exactly() {
    // prompt is "C:\Windows>" (11 chars): 19 more fill the 30 columns
    same("exact-width", 30, 8, &[Send("echo 12345678901"), Send("\x7f"), Send("X")]);
}

#[test]
fn prompt_at_the_bottom_grows_and_scrolls() {
    same(
        "bottom",
        24,
        5,
        &[
            Send("echo 1\r"),
            Send("echo 2\r"),
            Send("echo 3\r"),
            Send("echo aaaaaaaaaabbbbbbbbbbccccccccccdddddddddd"),
            Send("\x1b[H"),
            Send("Q"),
        ],
    );
}

#[test]
fn word_navigation_and_kill_keys() {
    same(
        "words",
        60,
        8,
        &[Send("echo one two three four"), Send("\x1b[1;5D\x1b[1;5D"), Send("X"), Send("\x1b[1;5C"), Send("Y"), Send("\x1b[1;5H")],
    );
}

#[test]
fn escape_clears_and_f_keys_recall() {
    same("fkeys", 60, 10, &[Send("echo first\r"), Send("echo second\r"), Send("ec"), Send("\x1b[19~"), Send("\x1b"), Send("\x1bOR")]);
}

#[test]
fn f7_history_popup() {
    same_drawing("f7", 60, 14, &[Send("echo one\r"), Send("echo two\r"), Send("echo three\r"), Send("\x1b[18~")]);
}

#[test]
fn f9_command_number_popup() {
    same_drawing("f9", 60, 14, &[Send("echo one\r"), Send("echo two\r"), Send("\x1b[20~"), Send("0")]);
}

#[test]
fn f2_copy_up_to_char_popup() {
    same_drawing("f2", 60, 10, &[Send("echo hello world\r"), Send("echo "), Send("\x1bOQ")]);
}

#[test]
fn tab_completion_via_wakeup_mask() {
    same("tab", 70, 10, &[Send("cd \\Wind"), Send("\t"), Send("\r"), Send("cd")]);
}

#[test]
fn wide_characters_wrap() {
    same("wide", 20, 8, &[Send("echo \u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}")]);
}

#[test]
fn doskey_macros_expand() {
    same("doskey", 70, 10, &[Send("doskey hi=echo hello $*\r"), Send("hi there\r"), Send("doskey /macros\r")]);
}

#[test]
fn doskey_multiline_macro() {
    same("doskey-multi", 70, 12, &[Send("doskey two=echo one$Techo two\r"), Send("two\r")]);
}

#[test]
fn doskey_history_listing() {
    same("doskey-history", 70, 12, &[Send("echo a\r"), Send("echo b\r"), Send("doskey /history\r")]);
}

#[test]
fn insert_key_toggles_overwrite() {
    same("insert", 60, 8, &[Send("echo abcdef"), Send("\x1b[D\x1b[D\x1b[D"), Send("\x1b[2~"), Send("XY")]);
}

#[test]
fn ctrl_c_abandons_the_line() {
    same("ctrl-c", 60, 8, &[Send("echo abandoned"), Send("\x03"), Send("echo next\r")]);
}

#[test]
fn f2_copies_the_previous_command_up_to_a_character() {
    same("f2-copy", 60, 10, &[Send("echo hello world\r"), Send("echo "), Send("\x1bOQ"), Send("w")]);
}

#[test]
fn f4_deletes_up_to_a_character() {
    same("f4-delete", 60, 10, &[Send("echo one two three"), Send("\x1b[H"), Send("\x1b[C\x1b[C"), Send("\x1bOS"), Send("t")]);
}

#[test]
fn f4_popup_drawing() {
    same_drawing("f4-popup", 60, 10, &[Send("echo one two three"), Send("\x1b[H"), Send("\x1bOS")]);
}

#[test]
fn f7_up_up_enter_runs_the_selected_command() {
    same(
        "f7-run",
        60,
        14,
        &[Send("echo one\r"), Send("echo two\r"), Send("echo three\r"), Send("\x1b[18~"), Send("\x1b[A\x1b[A"), Send("\r")],
    );
}

#[test]
fn f7_selection_highlight_moves() {
    same_drawing("f7-sel", 60, 14, &[Send("echo one\r"), Send("echo two\r"), Send("echo three\r"), Send("\x1b[18~"), Send("\x1b[A\x1b[A")]);
}

#[test]
fn f7_escape_closes_and_restores_the_screen() {
    same(
        "f7-esc",
        60,
        14,
        &[Send("echo one\r"), Send("echo two\r"), Send("ec"), Send("\x1b[18~"), Send("\x1b[A"), Send("\x1b"), Send("ho x")],
    );
}

#[test]
fn f7_delete_removes_an_entry() {
    same_drawing(
        "f7-del",
        60,
        14,
        &[Send("echo one\r"), Send("echo two\r"), Send("echo three\r"), Send("\x1b[18~"), Send("\x1b[A"), Send("\x1b[3~")],
    );
}

#[test]
fn f7_right_arrow_pastes_the_selection_into_the_line() {
    same("f7-right", 60, 14, &[Send("echo one\r"), Send("echo two\r"), Send("\x1b[18~"), Send("\x1b[A"), Send("\x1b[C")]);
}

#[test]
fn f7_scrolls_a_long_history() {
    // more entries than the 10 rows of the box
    let mut steps = Vec::new();
    for i in 0..14 {
        steps.push(Send(Box::leak(format!("echo n{i}\r").into_boxed_str())));
    }
    steps.push(Send("\x1b[18~"));
    steps.push(Send("\x1b[F"));
    same_drawing("f7-long", 60, 24, &steps);
}

#[test]
fn f9_enter_recalls_the_numbered_command() {
    same("f9-enter", 60, 14, &[Send("echo one\r"), Send("echo two\r"), Send("\x1b[20~"), Send("0"), Send("\r")]);
}

#[test]
fn f1_f5_f6_keys() {
    same("f1", 60, 10, &[Send("echo template\r"), Send("\x1bOP\x1bOP\x1bOP"), Send("\x1b[15~"), Send("\x1b[17~")]);
}

#[test]
fn popups_in_a_narrow_window() {
    same_drawing("narrow", 36, 8, &[Send("echo one\r"), Send("echo two\r"), Send("\x1b[18~")]);
}

#[test]
fn resize_narrower_while_editing_a_long_line() {
    same("resize-narrow", 60, 10, &[Send("echo aaaaaaaaaabbbbbbbbbbccccccccccdddddddddd"), Resize(30, 10), Send("XYZ")]);
}

#[test]
fn resize_wider_while_editing_a_wrapped_line() {
    same("resize-wide", 30, 10, &[Send("echo aaaaaaaaaabbbbbbbbbbccccccccccdddddddddd"), Resize(60, 10), Send("XYZ")]);
}

#[test]
fn resize_taller_and_shorter_with_output() {
    // Not compared with the OS pseudoconsole: after the window shrank and grew again conhost
    // repaints only the rows it still has in view and leaves the history it pushed up out of
    // sight. Ours keeps the terminal's scrollback, so everything comes back.
    let shot = run(
        true,
        40,
        12,
        "cmd.exe /q /d /k",
        &[Send("echo one\r"), Send("echo two\r"), Resize(40, 6), Send("echo three\r"), Resize(40, 12)],
    );
    assert_eq!(
        shot.lines,
        vec!["C:\\Windows>echo one", "one", "", "C:\\Windows>echo two", "two", "", "C:\\Windows>echo three", "three", "", "C:\\Windows>"],
        "{shot}"
    );
    assert_eq!(shot.cursor, (11, 9));
}

/// Same as `same`, for a program other than cmd.exe (skipped when it is not installed).
/// Returns what our console shows, so that the caller can check it is not just two empty screens.
fn same_program(name: &str, exe: &str, cmd: &str, cols: usize, rows: usize, steps: &[Step]) -> Shot {
    if !std::path::Path::new(exe).exists() {
        eprintln!("{name}: {exe} not installed, skipped");
        return Shot { lines: Vec::new(), styles: Vec::new(), cursor: (0, 0) };
    }
    let os = run(false, cols, rows, cmd, steps);
    let mine = run(true, cols, rows, cmd, steps);
    if os.lines != mine.lines || os.styles != mine.styles {
        panic!("{name}: screens differ\n--- OS conhost ---\n{os}\n--- native ---\n{mine}\n");
    }
    mine
}

#[test]
fn git_bash_dash_c_prints_its_output() {
    // Earlier this looked like "Git Bash prints nothing"; the cause was a test harness that did not
    // quote the arguments, not the console. This is the real command line.
    let exe = r"C:\Program Files\Git\bin\bash.exe";
    let cmd = format!("\"{exe}\" -c \"echo hello from bash; uname -s | tr a-z A-Z; echo done\"");
    let shot = same_program("bash -c", exe, &cmd, 80, 10, &[Wait(2500)]);
    if std::path::Path::new(exe).exists() {
        assert!(shot.lines.iter().any(|l| l == "hello from bash"), "{shot}");
        assert!(shot.lines.iter().any(|l| l == "done"), "{shot}");
    }
}

#[test]
fn git_bash_interactive_prompt_and_editing() {
    let exe = r"C:\Program Files\Git\bin\bash.exe";
    let cmd = format!("\"{exe}\" --norc --noprofile -i");
    let shot = same_program(
        "bash -i",
        exe,
        &cmd,
        80,
        10,
        &[Wait(1500), Send("echo one two\r"), Send("echo abc"), Send("\x1b[D\x1b[D"), Send("X"), Send("\r")],
    );
    if std::path::Path::new(exe).exists() {
        assert!(shot.lines.iter().any(|l| l == "one two"), "{shot}");
        assert!(shot.lines.iter().any(|l| l == "aXbc"), "{shot}");
    }
}

/// PowerShell 7 is not part of Windows: the tests look for it in `WT_PWSH7` (the path of pwsh.exe)
/// or its default install folder, and are skipped without it.
fn pwsh7() -> Option<String> {
    let candidates = [std::env::var("WT_PWSH7").unwrap_or_default(), r"C:\Program Files\PowerShell\7\pwsh.exe".to_string()];
    candidates.into_iter().find(|p| !p.is_empty() && std::path::Path::new(p).exists())
}

#[test]
fn pwsh7_runs_a_command_and_prints_the_result() {
    let Some(exe) = pwsh7() else {
        eprintln!("pwsh 7 not installed, skipped");
        return;
    };
    let cmd = format!("\"{exe}\" -NoProfile -NoLogo -Command \"Write-Host 'hello from pwsh'; 'a','b' | ForEach-Object {{ $_.ToUpper() }}; $PSVersionTable.PSVersion.Major\"");
    let shot = same_program("pwsh -Command", &exe, &cmd, 100, 10, &[WaitText("hello from pwsh"), Wait(1500)]);
    assert!(shot.lines.iter().any(|l| l == "hello from pwsh"), "{shot}");
    assert!(shot.lines.iter().any(|l| l == "7"), "{shot}");
}

#[test]
fn pwsh7_interactive_prompt_and_psreadline_editing() {
    let Some(exe) = pwsh7() else {
        eprintln!("pwsh 7 not installed, skipped");
        return;
    };
    let cmd = format!(
        "\"{exe}\" -NoProfile -NoLogo -NoExit -Command \"Set-PSReadLineOption -PredictionSource None -HistorySaveStyle SaveNothing\""
    );
    let shot = same_program(
        "pwsh interactive",
        &exe,
        &cmd,
        100,
        14,
        &[
            WaitText("PS C:\\Windows>"),
            Send("Write-Output ('o'+'ne two')\r"),
            WaitCount("PS C:\\Windows>", 2),
            // a VALID edited command, so no slow first-use error rendering can skew the timing
            Send("Write-Output abcdef"),
            Send("\x1b[D\x1b[D"), // two characters left
            Send("XY"),           // abcdXYef
            Send("\x1b[1;5D"),    // Ctrl+Left: back to the start of the word
            Send("_"),
            Send("\r"),
            WaitCount("PS C:\\Windows>", 3),
        ],
    );
    assert!(shot.lines.iter().any(|l| l == "one two"), "output of the first command: {shot}");
    assert!(shot.lines.iter().any(|l| l.starts_with("PS C:\\Windows> ")), "prompt: {shot}");
    // the edited line ran: XY inserted two characters before the end, "_" at the start of the word
    assert!(shot.lines.iter().any(|l| l.contains("Write-Output _abcdXYef")), "edited line: {shot}");
    assert!(shot.lines.iter().any(|l| l == "_abcdXYef"), "its output: {shot}");
}

#[test]
fn pwsh7_tab_completion_and_history() {
    let Some(exe) = pwsh7() else {
        eprintln!("pwsh 7 not installed, skipped");
        return;
    };
    let cmd = format!(
        "\"{exe}\" -NoProfile -NoLogo -NoExit -Command \"Set-PSReadLineOption -PredictionSource None -HistorySaveStyle SaveNothing\""
    );
    let shot = same_program(
        "pwsh tab",
        &exe,
        &cmd,
        100,
        14,
        &[
            WaitText("PS C:\\Windows>"),
            Send("Get-Chil\t"),
            Wait(400),
            Send("\x1b"),
            Wait(400),
            Send("Write-Output first\r"),
            Wait(500),
            Send("Write-Output second\r"),
            Wait(500),
            Send("\x1b[A\x1b[A"),
            Wait(300),
        ],
    );
    assert!(shot.lines.iter().any(|l| l == "first"), "{shot}");
    assert!(shot.lines.iter().any(|l| l == "second"), "{shot}");
    // two Up presses recall the older command
    assert!(shot.lines.last().is_some_and(|l| l.ends_with("Write-Output first")), "history recall: {shot}");
}

/// What wt sends for mouse input (SGR encoding): a console app that asked for ENABLE_MOUSE_INPUT must
/// see MOUSE_EVENT records, as it does under the OS conhost.
#[test]
fn mouse_events_reach_console_apps() {
    let probe = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mouseprobe.py");
    let cmd = format!("cmd.exe /q /d /c python \"{probe}\"");
    let shot = same_program(
        "mouse",
        r"C:\Windows\System32\cmd.exe",
        &cmd,
        100,
        14,
        &[
            WaitText("ready mode="),
            Send("\x1b[<0;5;3M"),  // left press at column 5, row 3
            Send("\x1b[<0;5;3m"),  // release
            Send("\x1b[<35;6;3M"), // motion, no button
            Send("\x1b[<64;6;3M"), // wheel up
            Send("\x1b[<65;6;3M"), // wheel down
            Send("\x1b[<18;7;4M"), // right press with ctrl
            Send("\x1b[<2;7;4m"),  // right release
            Wait(800),
        ],
    );
    assert!(shot.lines.iter().filter(|l| l.starts_with("MOUSE ")).count() >= 3, "{shot}");
}

#[test]
fn mouse_records_arrive_even_without_enable_mouse_input_like_conhost() {
    let probe = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mouseprobe.py");
    let cmd = format!("cmd.exe /q /d /c python \"{probe}\" off");
    let shot = same_program(
        "mouse off",
        r"C:\Windows\System32\cmd.exe",
        &cmd,
        100,
        8,
        &[WaitText("ready mode="), Send("\x1b[<0;5;3M"), Send("\x1b[<0;5;3m"), Send("\x1b[<64;6;3M"), Send("q"), Wait(600)],
    );
    // (measured: the OS delivers them regardless of the mode, so we must too)
    assert!(shot.lines.iter().filter(|l| l.starts_with("MOUSE ")).count() == 3, "{shot}");
    assert!(shot.lines.iter().any(|l| l.starts_with("KEY ")), "the key after the mouse input still arrives: {shot}");
}

/// Ctrl+Break must raise CTRL_BREAK_EVENT in the client, on both consoles.
#[test]
fn ctrl_break_reaches_the_client() {
    let probe = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/breakprobe.py");
    let cmd = format!("cmd.exe /q /d /c python \"{probe}\"");
    let shot = same_program("ctrl+break", r"C:\Windows\System32\cmd.exe", &cmd, 80, 8, &[WaitText("armed"), Break, Wait(800)]);
    assert!(shot.lines.iter().any(|l| l == "got CTRL_BREAK"), "{shot}");
}

/// `type` of a UTF-8 file under code page 65001: characters split across cmd's 512-byte chunks must come
/// out the same way as on the real console (whatever cmd itself does to them).
#[test]
fn utf8_type_across_chunk_boundaries() {
    let path = std::env::temp_dir().join(format!("wt-rs-utf8-{}.txt", std::process::id()));
    let mut text = String::new();
    for i in 0..6 {
        text.push_str(&format!("{i:06} 漢字かなカナ한국어 ✓ ★ → λ π Ω café naïve é 👍 🚀 🎉 中文测试 ─│┌┐└┘\r\n"));
    }
    std::fs::write(&path, text.as_bytes()).unwrap();
    let cmd = format!("cmd /c type {}\r", path.display());
    let steps = [Send("chcp 65001>nul\r"), Wait(400), Send(Box::leak(cmd.into_boxed_str())), WaitText("000005"), Wait(500)];
    let native = run(true, 120, 14, "cmd.exe", &steps);
    let ours = run(false, 120, 14, "cmd.exe", &steps);
    let _ = std::fs::remove_file(&path);
    let bad = |s: &Shot| s.lines.iter().map(|l| l.matches('\u{FFFD}').count()).sum::<usize>();
    println!("--- native\n{native}\n--- ours\n{ours}");
    assert_eq!(bad(&native), bad(&ours), "replacement characters differ from the real console");
}

/// cmd-rs (the Rust command interpreter in the sibling folder) is not part of this repository: the tests
/// look for it in `WT_CMDRS` or `../cmd-rs/target/release/cmd-rs.exe`, and are skipped without it.
fn cmd_rs() -> Option<String> {
    let sibling = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(r"..\..\..\cmd-rs\target\release\cmd-rs.exe");
    let candidates = [std::env::var("WT_CMDRS").unwrap_or_default(), sibling.display().to_string()];
    candidates.into_iter().find(|p| !p.is_empty() && std::path::Path::new(p).exists())
}

#[test]
fn cmd_rs_prompt_editing_and_history() {
    let Some(exe) = cmd_rs() else {
        eprintln!("cmd-rs not built, skipped");
        return;
    };
    let cmd = format!("\"{exe}\" /d");
    let steps = [
        Send("echo one two\r"),
        Send("echo abc"),
        Send("\x1b[D\x1b[D"),
        Send("X"),
        Send("\r"),
        Send("\x1b[A\x1b[A"),
        Send("\r"),
        Send("echo abandoned"),
        Send("\x03"),
        Send("echo next\r"),
    ];
    let shot = same_program("cmd-rs editing", &exe, &cmd, 80, 20, &steps);
    assert_eq!(shot.lines.iter().filter(|l| *l == "one two").count(), 2, "{shot}");
    assert!(shot.lines.iter().any(|l| l == "aXbc"), "{shot}");
    assert!(shot.lines.iter().any(|l| l == "next"), "{shot}");
    assert!(!shot.lines.iter().any(|l| l == "abandoned"), "{shot}");
}

/// cmd-rs completes with Tab the way cmd.exe does it: the console read returns early at the Tab, the
/// line is completed by the shell and handed back as the read's initial text.
#[test]
fn cmd_rs_tab_completion() {
    let Some(exe) = cmd_rs() else {
        eprintln!("cmd-rs not built, skipped");
        return;
    };
    let cmd = format!("\"{exe}\" /d");
    let steps = [
        Send("cd \\Wind"),
        Send("\t"),
        Send("\r"),
        Send("type win.in"),
        Send("\t"),
        Send(" >nul\r"),
        Send("cd /Wind"),
        Send("\t"),
        Send("\r"),
        Send("echo %SystemR"),
        Send("\t"),
        Send("\r"),
    ];
    let shot = same_program("cmd-rs tab", &exe, &cmd, 80, 20, &steps);
    assert!(shot.lines.iter().any(|l| l.ends_with(">cd \\Windows")), "{shot}");
    assert!(shot.lines.iter().any(|l| l.ends_with(">type win.ini >nul")), "{shot}");
    assert!(shot.lines.iter().any(|l| l.ends_with(">cd /Windows/")), "{shot}");
    assert!(shot.lines.iter().any(|l| l.to_lowercase().ends_with(">echo %systemroot%")), "{shot}");
}

/// Without /D cmd-rs reads its keys itself (ReadConsoleInput, cursor positioning, colour as it is
/// typed) instead of asking the console for a line: the screens must still be the same as under the
/// OS console. The welcome is left out (it shows the time) and history goes nowhere.
#[test]
fn cmd_rs_own_line_editor() {
    let Some(exe) = cmd_rs() else {
        eprintln!("cmd-rs not built, skipped");
        return;
    };
    let cmd = format!("\"{exe}\"");
    let long: &'static str = Box::leak(format!("echo {}end\r", "y".repeat(150)).into_boxed_str());
    let steps = [
        Send("echo one two\r"),
        // The editor can still be initialising under load. Wait for both
        // the echoed command and its output before exercising the keys.
        WaitCount("one two", 2),
        Send("echo abc"),
        Send("\x1b[D\x1b[D"),
        Send("X"),
        Send("\r"),
        Send("echo o"),
        Send("\x1b[C"),
        Send("\r"),
        Send("XXecho mid"),
        Send("\x01"),
        Send("\x1b[3~\x1b[3~"),
        Send("\x05"),
        Send("!\r"),
        WaitCount("mid!", 2),
        Send(long),
        WaitCount("yyend", 2),
        Send("\x12"),
        Send("aXb"),
        Send("\r"),
        WaitCount("aXbc", 3),
        Send("nosuchcommand-xyz"),
        WaitText("nosuchcommand-xyz"),
        Send("\x03"),
        Send("echo next\r"),
        WaitCount("next", 2),
    ];
    let shot = same_program("cmd-rs own editor", &exe, &cmd, 80, 30, &steps);
    assert_eq!(shot.lines.iter().filter(|l| *l == "one two").count(), 2, "{shot}");
    assert_eq!(shot.lines.iter().filter(|l| *l == "aXbc").count(), 2, "{shot}");
    assert!(shot.lines.iter().any(|l| l == "mid!"), "{shot}");
    assert!(shot.lines.iter().any(|l| l.ends_with("yyend")), "{shot}");
    assert!(shot.lines.iter().any(|l| l == "next"), "{shot}");
}

#[test]
fn cmd_rs_questions_and_pause() {
    let Some(exe) = cmd_rs() else {
        eprintln!("cmd-rs not built, skipped");
        return;
    };
    let cmd = format!("\"{exe}\" /d");
    let steps = [
        Send("pause\r"),
        Send("x"),
        Send("set /p V=Name: \r"),
        Send("Sample\r"),
        Send("echo [%V%]\r"),
        Send("pause\r"),
        Send("\x03"),
        Send("echo after\r"),
    ];
    let shot = same_program("cmd-rs questions", &exe, &cmd, 80, 20, &steps);
    assert!(shot.lines.iter().any(|l| l == "[Sample]"), "{shot}");
    assert!(shot.lines.iter().any(|l| l == "after"), "{shot}");
}
