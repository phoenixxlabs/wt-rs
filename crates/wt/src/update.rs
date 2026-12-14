//! The menu command is the only entry point. Only an explicit confirmation starts the verified installer.
use serde::Deserialize;
use std::{
    cell::RefCell,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::mpsc,
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        Networking::WinHttp::*,
        UI::WindowsAndMessaging::*,
    },
};

pub const READY: u32 = WM_APP + 21;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const LIMIT: usize = 65536;
const SETUP: &str = "wt-rs-setup.exe";
const CDN: (&str, &str) = ("cdn.phoenixxlabs.com", "/wt-rs/latest.json");
const GITHUB: (&str, &str) = ("api.github.com", "/repos/phoenixxlabs/wt-rs/releases/latest");
const INVALID: &str = "The release information is invalid.";
const NETWORK: &str = "Could not reach the update service. Please try again later.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}
#[derive(Debug, PartialEq)]
struct Offer {
    version: String,
    url: String,
    hash: String,
    size: usize,
}

pub(crate) fn version(s: &str) -> Result<[u32; 3]> {
    let mut parts = s.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next().ok_or(INVALID)?;
        if part.len() > 9 || !part.bytes().all(|c| c.is_ascii_digit()) || (part.len() > 1 && part.starts_with('0')) {
            return Err(INVALID);
        }
        *n = part.parse().map_err(|_| INVALID)?;
    }
    if parts.next().is_some() {
        return Err(INVALID);
    }
    Ok(numbers)
}

fn check(current: &str, get: impl Fn((&str, &str)) -> Result<(u32, Vec<u8>)>) -> Result<Option<Offer>> {
    for endpoint in [CDN, GITHUB] {
        let (status, data) = get(endpoint)?;
        if status == 404 {
            continue;
        }
        if status != 200 {
            return Err(NETWORK);
        }
        if data.len() > LIMIT {
            return Err(INVALID);
        }
        let release: Release = serde_json::from_slice(&data).map_err(|_| INVALID)?;
        let v = release.tag_name.strip_prefix('v').ok_or(INVALID)?;
        let mut assets = release.assets.iter().filter(|a| a.name == SETUP);
        let asset = assets.next().ok_or(INVALID)?;
        let hash = asset.digest.as_deref().and_then(|s| s.strip_prefix("sha256:")).ok_or(INVALID)?;
        if release.draft
            || release.prerelease
            || assets.next().is_some()
            || !(1..=64 * 1024 * 1024).contains(&asset.size)
            || hash.len() != 64
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(INVALID);
        }
        if version(v)? <= version(current)? {
            return Ok(None);
        }
        // Never take a download address or dialog text from release notes.
        let url = if endpoint == CDN {
            format!("https://cdn.phoenixxlabs.com/wt-rs/{v}/{SETUP}")
        } else {
            format!("https://github.com/phoenixxlabs/wt-rs/releases/download/v{v}/{SETUP}")
        };
        return Ok(Some(Offer { version: v.into(), url, hash: hash.to_ascii_lowercase(), size: asset.size as usize }));
    }
    Err("No public wt-rs release is available yet.")
}

struct Handle(*mut c_void);
impl Handle {
    fn new(p: *mut c_void) -> Result<Self> {
        if p.is_null() {
            Err(NETWORK)
        } else {
            Ok(Self(p))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn fetch((host, path): (&str, &str)) -> Result<(u32, Vec<u8>)> {
    request(host, path, LIMIT, false)
}

fn request(host: &str, path: &str, limit: usize, github_asset: bool) -> Result<(u32, Vec<u8>)> {
    let err = |_| NETWORK;
    unsafe {
        let agent = HSTRING::from(format!("wt-rs/{VERSION}"));
        let session = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 8000).map_err(err)?;
        let conn = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0))?;
        let req = Handle::new(WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        if !github_asset {
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()))
                .map_err(err)?;
        }
        WinHttpSendRequest(req.0, None, None, 0, 0, 0).map_err(err)?;
        WinHttpReceiveResponse(req.0, null_mut()).map_err(err)?;
        let mut code = 0u32;
        let mut len = 4;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut code as *mut u32).cast()),
            &mut len,
            null_mut(),
        )
        .map_err(err)?;
        let mut data = Vec::new();
        let mut buf = [0u8; 8192];
        if code != 200 {
            return Ok((code, data));
        }
        loop {
            let mut n = 0;
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).map_err(err)?;
            if n == 0 {
                break;
            }
            if data.len() + n as usize > limit {
                return Err(INVALID);
            }
            data.extend_from_slice(&buf[..n as usize]);
        }
        Ok((code, data))
    }
}

type Pending = (HWND, mpsc::Receiver<Result<Option<Offer>>>);
thread_local! {static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };}

pub fn start(hwnd: HWND) -> &'static str {
    if PENDING.with(|p| p.borrow().is_some()) {
        return "Already checking for updates";
    }
    let (tx, rx) = mpsc::channel();
    let id = hwnd.0 as usize;
    if std::thread::Builder::new()
        .spawn(move || {
            if tx.send(check(VERSION, fetch)).is_ok() {
                unsafe {
                    let _ = PostMessageW(Some(HWND(id as _)), READY, WPARAM(0), LPARAM(0));
                }
            }
        })
        .is_err()
    {
        return "Could not start the update check";
    }
    PENDING.set(Some((hwnd, rx)));
    "Checking for updates…"
}
pub fn cancel(hwnd: HWND) {
    PENDING.with(|p| {
        if p.borrow().as_ref().is_some_and(|(owner, _)| *owner == hwnd) {
            p.take();
        }
    });
}
pub fn finish(hwnd: HWND) {
    let Some(result) = PENDING.with(|p| {
        let pending = p.borrow();
        let (owner, rx) = pending.as_ref()?;
        if *owner != hwnd {
            return None;
        }
        rx.try_recv().ok()
    }) else {
        return;
    };
    cancel(hwnd);
    let (message, style) = match &result {
        Err(e) => (e.to_string(), MB_OK | MB_ICONWARNING),
        Ok(None) => (format!("wt-rs {VERSION} is up to date."), MB_OK | MB_ICONINFORMATION),
        Ok(Some(offer)) if crate::live::installed()=>(
            format!("Update all wt-rs windows to {}?\n\nSetup will verify the download and keep your shells running. Windows in use may switch after you finish editing settings or close a dialog.",offer.version),
            MB_YESNO|MB_DEFBUTTON2|MB_ICONINFORMATION),
        Ok(Some(offer)) => (
            format!(
                "wt-rs {} is available. You have {VERSION}.\n\nOpen the installer download in your browser? You choose when to run it.",
                offer.version
            ),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONINFORMATION,
        ),
    };
    let answer = unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(message), w!("wt-rs updates"), style) };
    if let (IDYES, Ok(Some(offer))) = (answer, result) {
        if crate::live::installed() {
            crate::wnd::with_app_of(hwnd, |a| a.toast("Downloading and verifying the update..."));
            std::thread::spawn(move || {
                if let Err(msg) = install(offer) {
                    unsafe {
                        MessageBoxW(None, &HSTRING::from(msg), w!("wt-rs update failed"), MB_OK | MB_ICONWARNING);
                    }
                }
            });
        } else {
            crate::wnd::open_url(hwnd, &offer.url);
        }
    }
}

fn verify(data: &[u8], offer: &Offer) -> Result<()> {
    use windows::Win32::Security::Cryptography::*;
    let mut digest = [0u8; 32];
    if data.len() != offer.size
        || unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut digest) }.is_err()
        || digest.iter().map(|b| format!("{b:02x}")).collect::<String>() != offer.hash
    {
        return Err("Installer verification failed. No update was applied.");
    }
    Ok(())
}
fn install(offer: Offer) -> Result<()> {
    use std::{
        fs,
        io::{self, Write},
        os::windows::process::CommandExt,
    };
    let (host, path) = offer.url.strip_prefix("https://").and_then(|url| url.split_once('/')).ok_or(INVALID)?;
    let (status, data) = request(host, &format!("/{path}"), offer.size, host == "github.com")?;
    if status != 200 {
        return Err(NETWORK);
    }
    verify(&data, &offer)?;
    let fail = "Could not apply the update. Check disk space and try again.";
    let id = unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(|_| fail)?;
    let dir = std::env::temp_dir().join(format!("wt-rs-{id:?}"));
    fs::create_dir(&dir).map_err(|_| fail)?;
    let exe = dir.join(SETUP);
    let result = (|| -> io::Result<_> {
        fs::File::create_new(&exe)?.write_all(&data)?;
        std::process::Command::new(&exe).arg("--update").creation_flags(0x08000000).status()
    })();
    let _ = fs::remove_file(&exe);
    let _ = fs::remove_dir(&dir);
    if result.is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err(fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verifies_exact_installer() {
        let offer = Offer {
            version: "1.2.3".into(),
            url: String::new(),
            size: 3,
            hash: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        assert!(verify(b"abc", &offer).is_ok());
        assert!(verify(b"abd", &offer).is_err());
        assert!(verify(b"abcx", &offer).is_err());
    }

    fn release(tag: &str) -> serde_json::Value {
        json!({"tag_name":tag,"draft":false,"prerelease":false,"assets":[{
            "name":SETUP,"size":100,"digest":format!("sha256:{}","a".repeat(64)),
            "browser_download_url":"https://example.invalid/untrusted"
        }]})
    }
    #[test]
    fn numeric_versions_and_fixed_download_paths() {
        let lookup = |tag: &str| {
            check("1.2.9", |endpoint| {
                assert_eq!(endpoint, CDN);
                Ok((200, release(tag).to_string().into_bytes()))
            })
        };
        assert_eq!(lookup("v1.2.10").unwrap().unwrap().url, "https://cdn.phoenixxlabs.com/wt-rs/1.2.10/wt-rs-setup.exe");
        assert_eq!(lookup("v1.2.9"), Ok(None));
        assert_eq!(lookup("v1.2.8"), Ok(None));
        for tag in ["v1.2.10-beta", "v1.2.3/../4", "v01.02.03", "1.2.3", "v1.2.3.4"] {
            assert!(lookup(tag).is_err());
        }
    }
    #[test]
    fn only_404_falls_back() {
        let offer = check("1.0.0", |endpoint| {
            if endpoint == CDN {
                Ok((404, vec![]))
            } else {
                assert_eq!(endpoint, GITHUB);
                Ok((200, release("v2.0.0").to_string().into_bytes()))
            }
        })
        .unwrap()
        .unwrap();
        assert_eq!(offer.url, "https://github.com/phoenixxlabs/wt-rs/releases/download/v2.0.0/wt-rs-setup.exe");
        for code in [301, 403, 500] {
            assert!(check(VERSION, |endpoint| {
                assert_eq!(endpoint, CDN);
                Ok((code, vec![]))
            })
            .is_err());
        }
        assert!(check(VERSION, |_| Ok((404, vec![]))).is_err());
    }
    #[test]
    fn malformed_releases_do_not_offer_downloads() {
        for key in ["draft", "prerelease", "assets", "tag_name"] {
            let mut data = release("v2.0.0");
            data[key] = json!(true);
            assert_eq!(check(VERSION, |_| Ok((200, data.to_string().into_bytes()))), Err(INVALID));
        }
        for key in ["size", "digest", "name"] {
            let mut data = release("v2.0.0");
            data["assets"][0][key] = json!(null);
            assert_eq!(check(VERSION, |_| Ok((200, data.to_string().into_bytes()))), Err(INVALID));
        }
        assert_eq!(check(VERSION, |_| Ok((200, vec![b' '; LIMIT + 1]))), Err(INVALID));
    }
}
