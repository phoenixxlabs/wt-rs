use crate::DEFAULT_SETTINGS_FILE;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) fn settings_text(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(DEFAULT_SETTINGS_FILE.to_owned()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub(super) fn load_or_create(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            match File::create_new(path) {
                Ok(mut f) => {
                    f.write_all(DEFAULT_SETTINGS_FILE.as_bytes())?;
                    Ok(DEFAULT_SETTINGS_FILE.to_owned())
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => fs::read_to_string(path),
                Err(e) => Err(e),
            }
        }
        result => result,
    }
}

/// Write and flush a sibling file before replacing settings or session data.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let (tmp, mut file) = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".wt-{}-{id}.tmp", std::process::id()));
        match File::create_new(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_utf8_is_never_treated_as_first_run() {
        let path = std::env::temp_dir().join(format!("wt-invalid-{}.json", std::process::id()));
        File::create_new(&path).unwrap().write_all(&[255]).unwrap();
        assert_eq!(load_or_create(&path).unwrap_err().kind(), ErrorKind::InvalidData);
        assert!(settings_text(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), [255]);
        fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn failed_replace_keeps_previous_file_and_removes_staging_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("wt-storage-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        assert_eq!(load_or_create(&path).unwrap(), DEFAULT_SETTINGS_FILE);
        let lock = File::options().read(true).share_mode(1).open(&path).unwrap();
        assert!(atomic_write(&path, b"{}").is_err());
        drop(lock);
        assert_eq!(fs::read_to_string(&path).unwrap(), DEFAULT_SETTINGS_FILE);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        atomic_write(&path, b"{}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{}");
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
