//! A console program that uses a second screen buffer the way full-screen programs do.
//! It advances one phase per key press so a test can look at the terminal between the phases.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::*;

fn put(h: HANDLE, s: &str) {
    let w: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let mut n = 0u32;
        let _ = WriteConsoleW(h, &w, Some(&mut n), None);
    }
}

fn row(h: HANDLE, x: i16, y: i16, len: usize) -> String {
    let mut buf = vec![0u16; len];
    let mut n = 0u32;
    unsafe {
        let _ = ReadConsoleOutputCharacterW(h, &mut buf, COORD { X: x, Y: y }, &mut n);
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn attr(h: HANDLE, x: i16, y: i16) -> u16 {
    let mut buf = [0u16; 1];
    let mut n = 0u32;
    unsafe {
        let _ = ReadConsoleOutputAttribute(h, &mut buf, COORD { X: x, Y: y }, &mut n);
    }
    buf[0]
}

fn info(h: HANDLE) -> CONSOLE_SCREEN_BUFFER_INFO {
    let mut i = CONSOLE_SCREEN_BUFFER_INFO::default();
    unsafe {
        let _ = GetConsoleScreenBufferInfo(h, &mut i);
    }
    i
}

fn wait_key(input: HANDLE) {
    loop {
        let mut rec = [INPUT_RECORD::default(); 1];
        let mut n = 0u32;
        unsafe {
            if ReadConsoleInputW(input, &mut rec, &mut n).is_err() || n == 0 {
                return;
            }
            if rec[0].EventType == KEY_EVENT as u16 && rec[0].Event.KeyEvent.bKeyDown.as_bool() {
                return;
            }
        }
    }
}

fn main() {
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE).unwrap();
        let input = GetStdHandle(STD_INPUT_HANDLE).unwrap();
        // no echo, no line editing: keys only advance the phases
        let _ = SetConsoleMode(input, CONSOLE_MODE(0));

        put(out, "PRIMARY-ONE\r\n");
        wait_key(input); // phase 1: the primary buffer is shown

        let sb = CreateConsoleScreenBuffer(0xC000_0000, 3, None, 1, None).expect("CreateConsoleScreenBuffer");
        put(sb, "SECOND-HIDDEN");
        SetConsoleActiveScreenBuffer(sb).expect("SetConsoleActiveScreenBuffer");
        wait_key(input); // phase 2: the second buffer is shown

        let _ = SetConsoleTextAttribute(sb, CONSOLE_CHARACTER_ATTRIBUTES(0x1C)); // light red on blue
        let _ = SetConsoleCursorPosition(sb, COORD { X: 2, Y: 3 });
        put(sb, "colour");
        put(out, "PRIMARY-WHILE-HIDDEN\r\n");

        let mut results = Vec::new();
        let mut check = |name: &str, ok: bool| results.push(format!("{name}={}", if ok { "ok" } else { "FAIL" }));
        check("second-text", row(sb, 0, 0, 13) == "SECOND-HIDDEN");
        check("primary-text", row(out, 0, 0, 11) == "PRIMARY-ONE");
        check("primary-hidden-write", row(out, 0, 1, 20) == "PRIMARY-WHILE-HIDDEN");
        check("primary-not-in-second", row(sb, 0, 1, 7) != "PRIMARY");
        check("second-colour", attr(sb, 2, 3) == 0x1C && attr(sb, 0, 0) == 0x07);
        let si = info(sb);
        check("second-cursor", si.dwCursorPosition.X == 8 && si.dwCursorPosition.Y == 3);
        let pi = info(out);
        check("primary-cursor", pi.dwCursorPosition.X == 0 && pi.dwCursorPosition.Y == 2);
        check("same-size", si.dwSize.X == pi.dwSize.X && si.dwSize.Y == pi.dwSize.Y);
        wait_key(input); // phase 3: still the second buffer, now with colour text

        SetConsoleActiveScreenBuffer(out).expect("back to the primary buffer");
        let _ = windows::Win32::Foundation::CloseHandle(sb);
        put(out, &format!("RESULTS {}\r\n", results.join(" ")));
        wait_key(input); // phase 4: the primary buffer is back, results printed
    }
}
