// Copies the bundled Microsoft ConPTY pair next to the built executable, and gives the exe its icon:
// the artwork is drawn here (no binary assets in the tree), written as an .ico and compiled in with rc.exe.
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let app_manifest = manifest.join("wt.manifest");
    println!("cargo:rerun-if-changed={}", app_manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", app_manifest.display());
    let src = manifest.join("..").join("..").join("vendor").join("conpty");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed=build.rs");
    // OUT_DIR = target/<profile>/build/wt-xxxx/out -> three levels up is target/<profile>.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if let Some(profile_dir) = out.ancestors().nth(3) {
        for f in ["conpty.dll", "OpenConsole.exe"] {
            let _ = std::fs::copy(src.join(f), profile_dir.join(f));
        }
    }
    embed_icon(&out);
}

fn embed_icon(out: &Path) {
    let ico = out.join("wt.ico");
    if std::fs::write(&ico, make_ico(&[16, 20, 24, 32, 40, 48, 64, 128, 256])).is_err() {
        return;
    }
    let rc_src = out.join("wt.rc");
    let _ = std::fs::write(&rc_src, "1 ICON \"wt.ico\"\n");
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found: the executable will have no embedded icon");
        return;
    };
    let res = out.join("wt.res");
    let ok = std::process::Command::new(&rc)
        .arg("/nologo")
        .arg(format!("/fo{}", res.display()))
        .arg(&rc_src)
        .current_dir(out)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bins={}", res.display());
    } else {
        println!("cargo:warning=rc.exe failed: the executable will have no embedded icon");
    }
}

fn find_rc() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RC") {
        return Some(PathBuf::from(p));
    }
    let root = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut vers: Vec<PathBuf> =
        std::fs::read_dir(&root).ok()?.flatten().map(|e| e.path()).filter(|p| p.join("x64").join("rc.exe").exists()).collect();
    vers.sort();
    vers.pop().map(|p| p.join("x64").join("rc.exe"))
}

// ---------------------------------------------------------------- artwork

fn seg_dist(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((px - (a.0 + t * dx)).powi(2) + (py - (a.1 + t * dy)).powi(2)).sqrt()
}

fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// One sample of the icon at (u, v) in 0..1: returns straight RGBA coverage-weighted colour.
fn sample(u: f32, v: f32) -> [f32; 4] {
    // rounded square body
    let (cx, cy, half, r) = (0.5, 0.5, 0.47, 0.21);
    let (qx, qy) = ((u - cx).abs() - (half - r), (v - cy).abs() - (half - r));
    let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
    if d > 0.0 {
        return [0.0; 4];
    }
    // diagonal blue -> violet -> pink
    let t = (u * 0.55 + v * 0.45).clamp(0.0, 1.0);
    let (c0, c1, c2) = ([0.23, 0.51, 0.96], [0.55, 0.36, 0.96], [0.93, 0.28, 0.60]);
    let mut c = if t < 0.55 { lerp(c0, c1, t / 0.55) } else { lerp(c1, c2, (t - 0.55) / 0.45) };
    // soft sheen on the upper half, darker rim
    let sheen = (1.0 - v * 2.0).max(0.0) * 0.16;
    c = lerp(c, [1.0, 1.0, 1.0], sheen);
    let rim = (-d / 0.035).clamp(0.0, 1.0);
    c = lerp([c[0] * 0.55, c[1] * 0.55, c[2] * 0.55], c, rim);
    // the prompt: a chevron and an underscore
    let w = 0.045;
    let g = seg_dist(u, v, (0.27, 0.30), (0.49, 0.50)).min(seg_dist(u, v, (0.49, 0.50), (0.27, 0.70))).min(seg_dist(
        u,
        v,
        (0.54, 0.70),
        (0.74, 0.70),
    ));
    // a faint shadow under the glyph, then the glyph itself
    let sh = (1.0 - ((g - w) / 0.03).clamp(0.0, 1.0)) * 0.0;
    let _ = sh;
    let glyph = (1.0 - ((g - w) / 0.012).clamp(0.0, 1.0)).clamp(0.0, 1.0);
    c = lerp(c, [1.0, 1.0, 1.0], glyph);
    [c[0], c[1], c[2], 1.0]
}

fn render(n: usize) -> Vec<u8> {
    let ss = 4;
    let mut px = vec![0u8; n * n * 4]; // BGRA, bottom-up rows written by the caller
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0.0f32; 4];
            for sy in 0..ss {
                for sx in 0..ss {
                    let u = (x as f32 + (sx as f32 + 0.5) / ss as f32) / n as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / ss as f32) / n as f32;
                    let s = sample(u, v);
                    acc[0] += s[0] * s[3];
                    acc[1] += s[1] * s[3];
                    acc[2] += s[2] * s[3];
                    acc[3] += s[3];
                }
            }
            let cnt = (ss * ss) as f32;
            let a = acc[3] / cnt;
            let (r, g, b) = if acc[3] > 0.0 { (acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3]) } else { (0.0, 0.0, 0.0) };
            let o = (y * n + x) * 4;
            px[o] = (b * 255.0 + 0.5) as u8;
            px[o + 1] = (g * 255.0 + 0.5) as u8;
            px[o + 2] = (r * 255.0 + 0.5) as u8;
            px[o + 3] = (a * 255.0 + 0.5) as u8;
        }
    }
    px
}

/// An .ico with one 32-bit DIB image per size.
fn make_ico(sizes: &[usize]) -> Vec<u8> {
    let mut images: Vec<Vec<u8>> = Vec::new();
    for &n in sizes {
        let px = render(n);
        let mut d = Vec::new();
        // BITMAPINFOHEADER (height is doubled: XOR bitmap + AND mask)
        d.extend_from_slice(&40u32.to_le_bytes());
        d.extend_from_slice(&(n as i32).to_le_bytes());
        d.extend_from_slice(&((n * 2) as i32).to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&32u16.to_le_bytes());
        d.extend_from_slice(&[0u8; 24]);
        for y in (0..n).rev() {
            d.extend_from_slice(&px[y * n * 4..(y + 1) * n * 4]);
        }
        let mask_row = n.div_ceil(32) * 4;
        d.extend(std::iter::repeat_n(0u8, mask_row * n)); // alpha channel does the masking
        images.push(d);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (i, &n) in sizes.iter().enumerate() {
        out.push(if n >= 256 { 0 } else { n as u8 });
        out.push(if n >= 256 { 0 } else { n as u8 });
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(images[i].len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += images[i].len();
    }
    for d in images {
        out.extend_from_slice(&d);
    }
    out
}
