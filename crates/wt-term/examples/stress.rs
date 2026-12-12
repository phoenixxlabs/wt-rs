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
        "short" => (240, 100_000, 1),
        "plain" | "colour" | "unicode" => (120, 100_000, 1),
        "multi" => (120, 25_000, 8),
        "continuous" => (120, 25_000, 1),
        "wrap" => (80, 20_000, 1),
        "idle" => (160, 0, 64),
        _ => panic!("use short, plain, colour, unicode, multi, continuous, wrap or idle"),
    };
    let start = Instant::now();
    let mut terms: Vec<_> = (0..panes).map(|_| Terminal::new(30, cols, 20_000, Theme::default())).collect();
    sample("allocated", start);
    let start = Instant::now();
    for t in &mut terms {
        for i in 0..count {
            let line=match case.as_str(){
                "short"=>format!("log {i:06}\r\n"),
                "colour"=>format!("\x1b[1;32mINFO\x1b[0m {i:06} \x1b[38;2;99;100;234mservice\x1b[0m \x1b]8;;https://example.org/test\x1b\\link\x1b]8;;\x1b\\\r\n"),
                "unicode"=>format!("log {i:06} \u{6f22}\u{5b57}\u{754c} \u{1f680} e\u{301} \u{03bb} \u{1f44d}\u{1f3fd} \u{2500}\u{2502}\r\n"),
                "continuous"=>format!("{i:06}{}", "a".repeat(114)),
                "wrap"=>format!("{i:06} {}{}\r\n","x".repeat(73),"\u{6f22}AB".repeat(60)),
                _=>format!("log {i:06} {} 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOP\r\n","the quick brown fox jumps"),
            };
            t.advance(line.as_bytes());
        }
        if count != 0 {
            assert_eq!(t.scrollback_len(), 20000);
        }
    }
    sample("filled", start);
    if count == 0 {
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
