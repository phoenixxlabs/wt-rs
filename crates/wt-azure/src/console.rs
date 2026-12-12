use crate::{
    cloud::{Size, Terminal},
    http::Socket,
    Result,
};
use std::{
    io::{self, Read, Write},
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};
use windows::Win32::{Foundation::HANDLE, System::Console::*};

pub fn size() -> Option<Size> {
    unsafe {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE).ok()?, &mut info).ok()?;
        let r = info.srWindow;
        Some((r.Right - r.Left + 1, r.Bottom - r.Top + 1))
    }
}

struct Mode(HANDLE, CONSOLE_MODE);
impl Mode {
    fn set(kind: STD_HANDLE, new: CONSOLE_MODE) -> Result<Self> {
        unsafe {
            let h = GetStdHandle(kind).map_err(|e| e.to_string())?;
            let mut old = CONSOLE_MODE::default();
            GetConsoleMode(h, &mut old).map_err(|e| e.to_string())?;
            SetConsoleMode(h, new).map_err(|e| e.to_string())?;
            Ok(Self(h, old))
        }
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        unsafe {
            let _ = SetConsoleMode(self.0, self.1);
        }
    }
}

enum Event {
    Input(String),
    End(Result<()>),
}

// A read can split a UTF-8 scalar. Carry only its incomplete suffix (at most
// three bytes) into the next read. The output sink borrows the same buffer.
fn read_stream(mut read: impl FnMut(&mut [u8]) -> Result<Option<usize>>, mut write: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut buf = [0; 8192 + 3];
    let mut tail = 0;
    while let Some(n) = read(&mut buf[tail..tail + 8192])? {
        let end = n + tail;
        let text = match std::str::from_utf8(&buf[..end]) {
            Ok(text) => text,
            Err(e) if e.error_len().is_none() => std::str::from_utf8(&buf[..e.valid_up_to()]).unwrap(),
            _ => return Err("Invalid UTF-8 in terminal stream.".into()),
        };
        if !text.is_empty() {
            write(text)?;
        }
        let used = text.len();
        tail = end - used;
        buf.copy_within(used..end, 0);
    }
    if tail != 0 {
        return Err("Incomplete UTF-8 at the end of the terminal stream.".into());
    }
    Ok(())
}

pub fn bridge(terminal: Terminal, ws: Socket, mut last: Size) -> Result<()> {
    let _input = Mode::set(STD_INPUT_HANDLE, ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_EXTENDED_FLAGS)?;
    let _output = Mode::set(
        STD_OUTPUT_HANDLE,
        ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN,
    )?;
    let ws = Arc::new(ws);
    let (tx, rx) = mpsc::sync_channel(2);
    let reader = ws.clone();
    let output = tx.clone();
    thread::spawn(move || {
        // Write directly on the receiving thread. A slow console applies
        // backpressure instead of queueing a String for every network frame.
        let mut out = io::stdout();
        let result =
            read_stream(|buf| reader.read(buf), |s| out.write_all(s.as_bytes()).and_then(|_| out.flush()).map_err(|e| e.to_string()));
        let _ = output.send(Event::End(result));
    });
    thread::spawn(move || {
        let result = read_stream(
            |buf| {
                let n = io::stdin().read(buf).map_err(|e| e.to_string())?;
                Ok((n != 0).then_some(n))
            },
            |s| tx.send(Event::Input(s.to_owned())).map_err(|_| "Input closed.".into()),
        );
        let _ = tx.send(Event::End(result));
    });
    // Resize HTTP latency must never stall the input or output loop.
    let (done, stop) = mpsc::channel::<()>();
    thread::spawn(move || {
        while let Err(mpsc::RecvTimeoutError::Timeout) = stop.recv_timeout(Duration::from_millis(250)) {
            if let Some(next) = size().filter(|s| *s != last) {
                if terminal.resize(next).is_err() {
                    eprintln!("\r\nCloud Shell resize failed. Reconnect if the display is out of sync.\r");
                }
                last = next;
            }
        }
    });
    let result = loop {
        match rx.recv() {
            Ok(Event::Input(s)) => {
                if let Err(e) = ws.send(&s) {
                    break Err(e);
                }
            }
            Ok(Event::End(result)) => break result,
            Err(_) => break Err("Terminal stream ended unexpectedly.".into()),
        }
    };
    drop(done);
    ws.shutdown();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_utf8() {
        let sample = "abc\u{1f600}\x1b[0m\u{6f22}e\u{301}";
        for size in 1..=sample.len() {
            let mut chunks = sample.as_bytes().chunks(size);
            let mut result = String::new();
            read_stream(
                |buf| {
                    Ok(chunks.next().map(|c| {
                        buf[..c.len()].copy_from_slice(c);
                        c.len()
                    }))
                },
                |s| {
                    result.push_str(s);
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(result, sample);
        }
    }

    #[test]
    fn corrupt_and_truncated_input() {
        for bytes in [&[0xff][..], &[0xf0, 0x9f][..]] {
            let mut chunk = Some(bytes);
            assert!(read_stream(
                |buf| Ok(chunk.take().map(|c| {
                    buf[..c.len()].copy_from_slice(c);
                    c.len()
                })),
                |_| Ok(())
            )
            .is_err());
        }
    }

    #[test]
    #[ignore = "offline 512 MiB sustained stream benchmark"]
    fn flood() {
        let mut remaining = 65536;
        let mut total = 0usize;
        let mut data = [b'X'; 8192];
        data[8191] = b'\n';
        read_stream(
            |buf| {
                if remaining == 0 {
                    return Ok(None);
                }
                remaining -= 1;
                buf.copy_from_slice(std::hint::black_box(&data));
                Ok(Some(data.len()))
            },
            |s| {
                assert_eq!(s.as_bytes(), data);
                total += s.len();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(total, 512 * 1024 * 1024);
    }
}
