//! The kitty graphics protocol (APC `G`): parsing a command and decoding its picture data.

use crate::sixel::{Image, MAX_PIXELS, MAX_SIDE};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_ID: AtomicU64 = AtomicU64::new(1 << 40);

/// The control keys of one command (`key=value,key=value;payload`).
#[derive(Default, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Cmd {
    pub action: char,
    pub format: u32,
    pub medium: char,
    pub width: u32,
    pub height: u32,
    pub compressed: bool,
    pub more: bool,
    pub id: u32,
    pub number: u32,
    pub placement: u32,
    pub cols: u32,
    pub rows: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    pub no_move: bool,
    pub quiet: u32,
    pub delete: char,
    pub size: u32,
    pub offset: u32,
    /// animation keys: r (frame), c (base frame / current frame), z (gap ms), s (state), v (loops), X (replace)
    pub frame: u32,
    pub base_frame: u32,
    pub current: u32,
    pub gap: u32,
    pub anim_state: u32,
    pub loops: u32,
    pub replace: bool,
}

/// Split `G<keys>;<payload>` (the leading `G` already removed) into keys and payload.
pub fn parse(data: &[u8]) -> (Cmd, &[u8]) {
    let (ctl, payload) = match data.iter().position(|b| *b == b';') {
        Some(i) => (&data[..i], &data[i + 1..]),
        None => (data, &data[data.len()..]),
    };
    let mut c = Cmd { action: 't', format: 32, medium: 'd', delete: 'a', ..Default::default() };
    for pair in ctl.split(|b| *b == b',') {
        let mut it = pair.splitn(2, |b| *b == b'=');
        let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
        if k.len() != 1 {
            continue;
        }
        let num = || std::str::from_utf8(v).ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let ch = v.first().map(|b| *b as char).unwrap_or('\0');
        match k[0] {
            b'a' => c.action = ch,
            b'f' => c.format = num(),
            b't' => c.medium = ch,
            b's' => c.width = num(),
            b'v' => c.height = num(),
            b'o' => c.compressed = ch == 'z',
            b'm' => c.more = num() == 1,
            b'i' => c.id = num(),
            b'I' => c.number = num(),
            b'p' => c.placement = num(),
            b'c' => c.cols = num(),
            b'r' => c.rows = num(),
            b'x' => c.src_x = num(),
            b'y' => c.src_y = num(),
            b'w' => c.src_w = num(),
            b'h' => c.src_h = num(),
            b'C' => c.no_move = num() == 1,
            b'q' => c.quiet = num(),
            b'd' => c.delete = ch,
            b'z' => c.gap = num(),
            b'X' => c.replace = num() == 1,
            b'S' => c.size = num(),
            b'O' => c.offset = num(),
            _ => {}
        }
    }
    // the same letters mean different things for animation commands
    match c.action {
        'f' => {
            c.frame = c.rows;
            c.base_frame = c.cols;
        }
        'a' => {
            c.frame = c.rows;
            c.current = c.cols;
            c.anim_state = c.width;
            c.loops = c.height;
        }
        _ => {}
    }
    (c, payload)
}

pub fn base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in input {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Medium `f` (a file) or `t` (a temporary file, deleted after reading). The payload is the
/// base64 path. Only regular files are read; a temp file is deleted only when it lives in the
/// temp directory and its name contains `tty-graphics-protocol`, as the protocol requires.
pub fn read_file(cmd: &Cmd, path_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let path = std::path::PathBuf::from(String::from_utf8(path_bytes.to_vec()).map_err(|_| "EINVAL:bad path".to_string())?);
    let meta = std::fs::metadata(&path).map_err(|_| "ENOENT:cannot open the file".to_string())?;
    if !meta.is_file() {
        return Err("EBADF:not a regular file".into());
    }
    if meta.len() > 64 << 20 {
        return Err("EFBIG:file too large".into());
    }
    let data = std::fs::read(&path).map_err(|_| "ENOENT:cannot read the file".to_string())?;
    if cmd.medium == 't' {
        let in_temp = path.parent().is_some_and(|p| std::fs::canonicalize(p).ok() == std::fs::canonicalize(std::env::temp_dir()).ok());
        if in_temp && path.file_name().is_some_and(|n| n.to_string_lossy().contains("tty-graphics-protocol")) {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(data)
}

#[cfg(windows)]
mod shm {
    use std::ffi::c_void;
    extern "system" {
        pub fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
        pub fn MapViewOfFile(h: *mut c_void, access: u32, hi: u32, lo: u32, bytes: usize) -> *mut c_void;
        pub fn UnmapViewOfFile(p: *const c_void) -> i32;
        pub fn VirtualQuery(p: *const c_void, info: *mut Mbi, len: usize) -> usize;
        pub fn CloseHandle(h: *mut c_void) -> i32;
    }
    #[repr(C)]
    pub struct Mbi {
        pub base: *mut c_void,
        pub alloc_base: *mut c_void,
        pub alloc_protect: u32,
        pub partition: u16,
        pub region_size: usize,
        pub state: u32,
        pub protect: u32,
        pub kind: u32,
    }
}

/// Medium `s`: a named shared-memory object (Windows file mapping). The payload is the base64
/// name. Reads `S` bytes from offset `O` (or to the end of the mapping) and leaves the object
/// alone: the sender owns it.
#[cfg(windows)]
pub fn read_shm(cmd: &Cmd, name_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let name = String::from_utf8(name_bytes.to_vec()).map_err(|_| "EINVAL:bad name".to_string())?;
    let wide: Vec<u16> = name.trim_start_matches('/').encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = shm::OpenFileMappingW(4, 0, wide.as_ptr()); // FILE_MAP_READ
        if h.is_null() {
            return Err("ENOENT:no such shared memory object".into());
        }
        let view = shm::MapViewOfFile(h, 4, 0, 0, 0);
        let result = if view.is_null() {
            Err("EINVAL:cannot map the object".to_string())
        } else {
            let mut mbi: shm::Mbi = std::mem::zeroed();
            let total = if shm::VirtualQuery(view, &mut mbi, std::mem::size_of::<shm::Mbi>()) != 0 { mbi.region_size } else { 0 };
            let off = cmd.offset as usize;
            let len = if cmd.size > 0 { cmd.size as usize } else { total.saturating_sub(off) };
            if off + len > total || len > 64 << 20 {
                Err("EINVAL:size out of range".to_string())
            } else {
                Ok(std::slice::from_raw_parts((view as *const u8).add(off), len).to_vec())
            }
        };
        if !view.is_null() {
            shm::UnmapViewOfFile(view);
        }
        shm::CloseHandle(h);
        result
    }
}

#[cfg(not(windows))]
pub fn read_shm(_cmd: &Cmd, _name: &[u8]) -> Result<Vec<u8>, String> {
    Err("EINVAL:shared memory is not supported here".into())
}

pub fn new_id() -> u64 {
    id()
}

fn id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Turn the transmitted bytes into a picture. `Err` carries the protocol's error text.
pub fn decode(cmd: &Cmd, mut bytes: Vec<u8>) -> Result<Image, String> {
    if cmd.compressed {
        bytes = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&bytes, 256 << 20)
            .map_err(|_| "EINVAL:could not decompress the data".to_string())?;
    }
    let (w, h, rgba) = match cmd.format {
        100 => {
            let mut dec = png::Decoder::new(std::io::Cursor::new(&bytes));
            dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            let mut reader = dec.read_info().map_err(|e| format!("EBADPNG:{e}"))?;
            let mut buf = vec![0u8; reader.output_buffer_size().ok_or("EBADPNG:too large")?];
            let info = reader.next_frame(&mut buf).map_err(|e| format!("EBADPNG:{e}"))?;
            let (w, h) = (info.width as usize, info.height as usize);
            if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
                return Err("EFBIG:picture too large".into());
            }
            let src = &buf[..info.buffer_size()];
            let mut out = Vec::with_capacity(w * h * 4);
            match info.color_type {
                png::ColorType::Rgba => out.extend_from_slice(src),
                png::ColorType::Rgb => src.as_chunks::<3>().0.iter().for_each(|p| out.extend_from_slice(&[p[0], p[1], p[2], 255])),
                png::ColorType::Grayscale => src.iter().for_each(|g| out.extend_from_slice(&[*g, *g, *g, 255])),
                png::ColorType::GrayscaleAlpha => {
                    src.as_chunks::<2>().0.iter().for_each(|p| out.extend_from_slice(&[p[0], p[0], p[0], p[1]]))
                }
                png::ColorType::Indexed => return Err("EBADPNG:unexpanded palette".into()),
            }
            (w, h, out)
        }
        24 | 32 => {
            let (w, h) = (cmd.width as usize, cmd.height as usize);
            if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
                return Err("EFBIG:picture too large or size missing".into());
            }
            let bpp = if cmd.format == 24 { 3 } else { 4 };
            if bytes.len() < w * h * bpp {
                return Err("EINVAL:not enough data for s x v pixels".into());
            }
            let mut out = Vec::with_capacity(w * h * 4);
            if bpp == 4 {
                out.extend_from_slice(&bytes[..w * h * 4]);
            } else {
                bytes[..w * h * 3].as_chunks::<3>().0.iter().for_each(|p| out.extend_from_slice(&[p[0], p[1], p[2], 255]));
            }
            (w, h, out)
        }
        _ => return Err("EINVAL:unsupported format".into()),
    };
    Ok(Image { id: id(), width: w, height: h, rgba: Arc::new(rgba) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_payload() {
        let (c, p) = parse(b"a=T,f=24,s=2,v=1,i=7,m=1,q=2,c=4;QUJD");
        assert_eq!((c.action, c.format, c.width, c.height, c.id, c.more, c.quiet, c.cols), ('T', 24, 2, 1, 7, true, 2, 4));
        assert_eq!(p, b"QUJD");
        let (c, p) = parse(b"m=0");
        assert!(!c.more && p.is_empty());
    }

    #[test]
    fn base64_decodes_with_and_without_padding() {
        assert_eq!(base64(b"QUJD").unwrap(), b"ABC");
        assert_eq!(base64(b"QUI=").unwrap(), b"AB");
        assert_eq!(base64(b"QUI").unwrap(), b"AB");
        assert!(base64(b"QU*J").is_none());
    }

    #[test]
    fn raw_rgb_and_rgba_decode() {
        let (c, _) = parse(b"f=24,s=2,v=1");
        let img = decode(&c, vec![255, 0, 0, 0, 255, 0]).unwrap();
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(&img.rgba[..8], &[255, 0, 0, 255, 0, 255, 0, 255]);
        let (c, _) = parse(b"f=32,s=1,v=1");
        assert_eq!(&decode(&c, vec![1, 2, 3, 4]).unwrap().rgba[..], &[1, 2, 3, 4]);
        assert!(decode(&c, vec![1, 2]).is_err(), "too little data");
    }

    #[test]
    fn zlib_compressed_data_decodes() {
        let raw = vec![9u8; 4 * 4 * 3];
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
        let (c, _) = parse(b"f=24,s=4,v=4,o=z");
        let img = decode(&c, packed).unwrap();
        assert_eq!(img.rgba[0], 9);
    }

    #[test]
    fn png_data_decodes() {
        // a 2x1 RGBA PNG written with the png crate itself
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 2, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[10, 20, 30, 255, 40, 50, 60, 128]).unwrap();
        }
        let (c, _) = parse(b"f=100");
        let img = decode(&c, out).unwrap();
        assert_eq!((img.width, img.height), (2, 1));
        assert_eq!(&img.rgba[..], &[10, 20, 30, 255, 40, 50, 60, 128]);
        assert!(decode(&c, vec![1, 2, 3]).is_err());
    }

    #[test]
    fn file_media_reads_and_temp_files_are_deleted() {
        let p = std::env::temp_dir().join(format!("wt-tty-graphics-protocol-{}.bin", std::process::id()));
        std::fs::write(&p, [1u8, 2, 3, 4]).unwrap();
        let (c, _) = parse(b"t=t,f=32,s=1,v=1");
        let got = read_file(&c, p.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(got, [1, 2, 3, 4]);
        assert!(!p.exists(), "temp file removed");
        let other = std::env::temp_dir().join(format!("wt-keep-{}.bin", std::process::id()));
        std::fs::write(&other, [0u8]).unwrap();
        read_file(&c, other.to_string_lossy().as_bytes()).unwrap();
        assert!(other.exists(), "files without the marker name are kept");
        let _ = std::fs::remove_file(&other);
        assert!(read_file(&c, b"C:/definitely/not/here").is_err());
        assert!(read_file(&c, std::env::temp_dir().to_string_lossy().as_bytes()).is_err(), "directories refused");
    }

    #[cfg(windows)]
    #[test]
    fn shared_memory_is_read_by_name() {
        use std::ffi::c_void;
        extern "system" {
            fn CreateFileMappingW(f: isize, a: *const c_void, prot: u32, hi: u32, lo: u32, name: *const u16) -> *mut c_void;
            fn MapViewOfFile(h: *mut c_void, access: u32, hi: u32, lo: u32, bytes: usize) -> *mut c_void;
            fn CloseHandle(h: *mut c_void) -> i32;
        }
        let name = format!("wt-rs-kitty-test-{}", std::process::id());
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let h = CreateFileMappingW(-1, std::ptr::null(), 4, 0, 16, wide.as_ptr()); // PAGE_READWRITE
            assert!(!h.is_null());
            let v = MapViewOfFile(h, 2, 0, 0, 16) as *mut u8; // FILE_MAP_WRITE
            std::slice::from_raw_parts_mut(v, 16)[4..8].copy_from_slice(&[9, 8, 7, 6]);
            let (mut c, _) = parse(b"t=s,f=32,s=1,v=1,S=4,O=4");
            c.medium = 's';
            assert_eq!(read_shm(&c, name.as_bytes()).unwrap(), [9, 8, 7, 6]);
            c.size = 1 << 20;
            assert!(read_shm(&c, name.as_bytes()).is_err(), "out of range");
            assert!(read_shm(&c, b"wt-rs-no-such-object").is_err());
            CloseHandle(h);
        }
    }

    #[test]
    fn oversized_pictures_are_refused() {
        let (c, _) = parse(b"f=32,s=60000,v=60000");
        assert!(decode(&c, vec![0; 16]).is_err());
    }
}
