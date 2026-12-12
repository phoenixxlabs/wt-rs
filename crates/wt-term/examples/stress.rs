//! Reproducible emulator stress workload. Run each case in its own process.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
use wt_term::*;

fn sample(label: &str, start: Instant) {
    println!("{label} {:.3}", start.elapsed().as_secs_f64());
    std::thread::sleep(Duration::from_millis(100));
}

fn digest(t: &Terminal) -> u64 {
    let mut hash = DefaultHasher::new();
    let (lo, hi) = t.id_range();
    (lo, hi, t.primary_cursor(), t.primary_pending_wrap()).hash(&mut hash);
    for id in lo..hi {
        let r = t.row_by_id(id).unwrap();
        r.wrapped.hash(&mut hash);
        r.cells.hash(&mut hash);
    }
    hash.finish()
}

fn main() {
    let case = std::env::args().nth(1).unwrap_or_else(|| "plain".into());
    let (cols, count, panes) = match case.as_str() {
        "dense" | "rainbow" => (120, 22000, 1),
        "glyphs" => (120, 210_000, 1),
        "images" => (120, 80, 1),
        "links" => (120, 180000, 1),
        "repeat" | "logs" => (120, 22_000, 8),
        "fleet" => (120, 22_000, 32),
        "short" => (240, 100_000, 1),
        "plain" | "colour" | "unicode" => (120, 100_000, 1),
        "multi" => (120, 25_000, 8),
        "continuous" => (120, 25_000, 1),
        "wrap" => (80, 20_000, 1),
        "sparse" => (320, 0, 128),
        "idle" => (160, 0, 64),
        _ => panic!("unknown workload: {case}"),
    };
    let start = Instant::now();
    let mut terms: Vec<_> =
        (0..panes).map(|_| Terminal::new(if case == "sparse" { 90 } else { 30 }, cols, 20_000, Theme::default())).collect();
    sample("allocated", start);
    let start = Instant::now();
    if case == "images" {
        let t = &mut terms[0];
        let pixels = "AAAA".repeat(256 * 256);
        for id in 1..=count {
            t.advance(format!("\x1b_Ga=T,f=24,s=256,v=256,C=1,i={id},q=2;{pixels}\x1b\\").as_bytes());
            for _ in 0..7 {
                t.advance(format!("\x1b_Ga=f,f=24,s=1,v=1,c=1,i={id},q=2;/wAA\x1b\\").as_bytes());
            }
            assert_eq!(t.anims.get(&(id as u32)).unwrap().frames.len(), 8);
            t.advance(format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\").as_bytes());
        }
        sample("cleared", start);
        println!("retained animations {}", t.anims.len());
        std::hint::black_box(&terms);
        return;
    }
    let gradient = (0..119).map(|i| format!("\x1b[38;2;{};{};255mX", i, 200 - i)).collect::<String>();
    for t in &mut terms {
        for i in 0..count {
            let line = match case.as_str() {
                "dense" => format!("{gradient}\x1b[0m\r\n"),
                "rainbow" => format!("\x1b[48;5;{}m{gradient}\x1b[0m\r\n",i%200),
                "glyphs" => format!("z{}{}{}\r\n",char::from_u32(0x300+(i%80) as u32).unwrap(),char::from_u32(0x300+((i/80)%80) as u32).unwrap(),char::from_u32(0x300+((i/6400)%80) as u32).unwrap()),
                "links" => format!("\x1b]8;;https://example.org/build/{i}/{}\x1b\\job{i}\x1b]8;;\x1b\\\r\n","x".repeat(200)),
                "repeat" => "\x1b[32mINFO\x1b[0m waiting for work\r\n".to_string(),
                "logs" => format!("\x1b[32mINFO\x1b[0m {i:06} \x1b[33mwarn\x1b[0m log message\r\n"),
                "short" => format!("log {i:06}\r\n"),
                "colour" => format!("\x1b[1;32mINFO\x1b[0m {i:06} \x1b[38;2;99;100;234mservice\x1b[0m \x1b]8;;https://example.org/test\x1b\\link\x1b]8;;\x1b\\\r\n"),
                "unicode" => format!("log {i:06} \u{6f22}\u{5b57}\u{754c} \u{1f680} e\u{301} \u{03bb} \u{1f44d}\u{1f3fd} \u{2500}\u{2502}\r\n"),
                "continuous" => format!("{i:06}{}", "a".repeat(114)),
                "wrap" => format!("{i:06} {}{}\r\n","x".repeat(73),"\u{6f22}AB".repeat(60)),
                _ => format!("log {i:06} {} 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOP\r\n","the quick brown fox jumps"),
            };
            t.advance(line.as_bytes());
        }
        if count != 0 {
            assert_eq!(t.scrollback_len(), 20000);
        }
    }
    sample("filled", start);
    if case == "links" || case == "glyphs" {
        let t = &terms[0];
        let (lo, hi) = t.id_range();
        let mut valid = 0;
        for (i, id) in (lo..hi - 1).enumerate() {
            let n = count - (hi - lo - 1) as usize + i;
            let r = t.row_by_id(id).unwrap();
            if case == "links" {
                if t.link_of(&r.cells[0]).is_some_and(|v| v.uri == format!("https://example.org/build/{n}/{}", "x".repeat(200))) {
                    valid += 1;
                }
            } else {
                let expected = format!(
                    "z{}{}{}",
                    char::from_u32(0x300 + (n % 80) as u32).unwrap(),
                    char::from_u32(0x300 + ((n / 80) % 80) as u32).unwrap(),
                    char::from_u32(0x300 + ((n / 6400) % 80) as u32).unwrap()
                );
                if t.grapheme(&r.cells[0]) == Some(expected.as_str()) {
                    valid += 1;
                }
            }
        }
        println!("valid {valid} of {}", hi - lo - 1);
    }
    if count == 0 {
        if case == "sparse" {
            for t in &mut terms {
                t.advance(b"user@machine> ");
                t.resize(100, 360);
                t.advance(b"\x1b[?1049hstatus");
                t.resize(96, 340);
            }
            sample("dual", start);
            for t in &mut terms {
                t.advance(b"\x1b[?1049l");
            }
            sample("primary", start);
        }
        std::hint::black_box(&terms);
        return;
    }
    let t = &mut terms[0];
    println!("digest {:016x}", digest(t));
    let start = Instant::now();
    let hits = t.find_all("99", true, usize::MAX);
    let (lo, hi) = t.id_range();
    let text =
        t.selection_text(&Selection { anchor: Point { row: lo, col: 0 }, head: Point { row: hi - 1, col: 0 }, mode: SelMode::Lines });
    println!("search {} {}", hits.len(), text.len());
    drop(text);
    drop(hits);
    sample("searched", start);
    let start = Instant::now();
    for (rows, width) in [(80, cols), (24, cols), (30, cols / 2), (32, cols * 2), (30, cols)] {
        t.resize(rows, width);
    }
    sample("resized", start);
    println!("digest {:016x}", digest(t));
    for t in &mut terms {
        t.advance(b"\x1b[3J");
    }
    sample("cleared", Instant::now());
    std::hint::black_box(&terms);
}
