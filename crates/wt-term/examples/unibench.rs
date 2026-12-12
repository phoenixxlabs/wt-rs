// Times the benchmark's workloads fed straight into the emulator (no console server, no renderer).
use std::time::Instant;
use wt_term::*;

fn main() {
    let mut uni = String::new();
    for i in 0..50_000u32 {
        uni.push_str(&format!("{i:06} 漢字かなカナ한국어 ✓ ★ → λ π Ω café naïve e\u{301} 👍 🚀 🎉 中文测试 ─│┌┐└┘\r\n"));
    }
    let mut plain = String::new();
    for i in 0..200_000u32 {
        plain.push_str(&format!(
            "{i:08} the quick brown fox jumps over the lazy dog 0123456789 abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOP\r\n"
        ));
    }
    for (name, data) in [("unicode", &uni), ("plain", &plain)] {
        let mut t = Terminal::new(30, 120, 9001, Theme::default());
        let s = Instant::now();
        for chunk in data.as_bytes().chunks(4096) {
            t.advance(chunk);
        }
        let el = s.elapsed().as_secs_f64();
        println!("{name}: {} MB in {el:.3}s = {:.1} MB/s", data.len() / 1_000_000, data.len() as f64 / el / 1e6);
    }
}
