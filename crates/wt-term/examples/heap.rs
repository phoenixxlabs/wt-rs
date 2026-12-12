//! Live Rust heap attribution. This allocator is linked only into this example.
//! No timing results: accounting every allocation affects throughput.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Duration,
};
use wt_term::{grid::Grid, Terminal, Theme};

static BYTES: AtomicUsize = AtomicUsize::new(0);
struct Meter;

#[global_allocator]
static ALLOC: Meter = Meter;

// SAFETY: all allocation and release operations delegate the original layout
// and pointer to System. Accounting uses only non-allocating atomic operations.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            BYTES.fetch_add(layout.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        BYTES.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(p, layout) };
    }
}

fn live() -> usize {
    BYTES.load(Relaxed)
}

fn report(label: &str, bytes: usize) {
    println!("{label} {} bytes", bytes);
    std::thread::sleep(Duration::from_millis(150));
}

fn main() {
    let case = std::env::args().nth(1).unwrap_or_else(|| "fleet".into());
    let (count, rounds) = match case.as_str() {
        "fleet" => (32, 12),
        "random" => (8, 4),
        "links" => (1, 12),
        _ => panic!("choose fleet, random or links"),
    };
    report("start", 0);
    let baseline = live();
    let mut panes: Vec<_> = (0..count).map(|_| Terminal::new(30, 120, 20000, Theme::default())).collect();
    let initial = live();
    report("initial", initial - baseline);
    let mut state = 42u64;
    let suffix = "x".repeat(200);
    for round in 0..rounds {
        for pane in &mut panes {
            for i in 0..22_000 {
                match case.as_str() {
                    "links" => {
                        pane.advance(format!("\x1b]8;;https://example.org/{round}/{i}/{suffix}\x1b\\job{i}\x1b]8;;\x1b\\\r\n").as_bytes())
                    }
                    "random" => {
                        let mut row = [0u8; 100];
                        for byte in &mut row {
                            state ^= state << 13;
                            state ^= state >> 7;
                            state ^= state << 17;
                            *byte = b' ' + (state % 95) as u8;
                        }
                        pane.advance(&row);
                        pane.advance(b"\r\n");
                    }
                    _ => pane.advance(
                        format!("log {i:06} the quick brown fox jumps 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOP\r\n")
                            .as_bytes(),
                    ),
                }
            }
            assert_eq!(pane.scrollback_len(), 20_000);
        }
        report("filled", live() - baseline);
        if round + 1 < rounds {
            for pane in &mut panes {
                pane.advance(b"\x1b[3J");
            }
            report("cleared", live() - baseline);
        }
    }
    drop(suffix);
    let full = live();
    for pane in &mut panes {
        pane.main = Grid::new(0, 0, 0);
    }
    let other = live();
    report("grid", full - other);
    report("other", other - baseline);
    drop(panes);
    report("remaining", live().saturating_sub(baseline));
}
