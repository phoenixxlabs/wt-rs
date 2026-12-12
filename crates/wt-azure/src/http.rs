//! Synchronous HTTPS and WebSocket transport using Windows TLS and proxy settings.
use crate::Result;
use serde_json::Value;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::Networking::WinHttp::*,
};

struct Handle(*mut c_void);
impl Handle {
    fn new(p: *mut c_void) -> Result<Self> {
        if p.is_null() {
            Err(format!("WinHTTP: {}", std::io::Error::last_os_error()))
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

pub struct Request {
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

fn network(e: windows::core::Error) -> String {
    format!("WinHTTP request failed ({:#x})", e.code().0)
}

impl Request {
    fn new(host: &str, path: &str, method: &str) -> Result<Self> {
        unsafe {
            let session =
                Handle::new(WinHttpOpen(w!("wt-azure/0.1"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(session.0, 10000, 15000, 30000, 120000).map_err(network)?;
            let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0))?;
            let request = Handle::new(WinHttpOpenRequest(
                connection.0,
                &HSTRING::from(method),
                &HSTRING::from(path),
                PCWSTR::null(),
                PCWSTR::null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()))
                .map_err(network)?;
            Ok(Self { request, _connection: connection, _session: session })
        }
    }
    fn send(&self, headers: &str, body: &str) -> Result<u32> {
        let h = self.request.0;
        let headers: Vec<_> = headers.encode_utf16().collect();
        let len = body.len() as u32;
        unsafe {
            WinHttpSendRequest(
                h,
                (!headers.is_empty()).then_some(headers.as_slice()),
                (!body.is_empty()).then_some(body.as_ptr().cast()),
                len,
                len,
                0,
            )
            .map_err(network)?;
            WinHttpReceiveResponse(h, null_mut()).map_err(network)?;
            let mut code = 0u32;
            let mut n = 4;
            WinHttpQueryHeaders(
                h,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&mut code as *mut u32).cast()),
                &mut n,
                null_mut(),
            )
            .map_err(network)?;
            Ok(code)
        }
    }
}

pub fn json(host: &str, path: &str, method: &str, body: &str, token: &str, referer: Option<&str>) -> Result<Value> {
    let req = Request::new(host, path, method)?;
    let mut headers = format!("Authorization: Bearer {token}\r\nContent-Type: application/json\r\n");
    if let Some(url) = referer {
        headers.push_str(&format!("Referer: {url}\r\n"));
    }
    let status = req.send(&headers, body)?;
    if !(200..300).contains(&status) {
        return Err(match status {
            401 | 403 => format!("Azure denied access (HTTP {status}). Check your tenant and run az login again."),
            404 => "Azure resource unavailable (404). Finish Cloud Shell setup at https://shell.azure.com first.".into(),
            _ => format!("Azure returned HTTP {status}."),
        });
    }
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let mut n = 0;
        unsafe {
            WinHttpReadData(req.request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut n).map_err(network)?;
        }
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buffer[..n as usize]);
        if data.len() > 1024 * 1024 {
            return Err("Azure response exceeded 1 MiB.".into());
        }
    }
    if data.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&data).map_err(|_| "Expected JSON from Cloud Shell.".into())
}

pub struct Socket {
    ws: Handle,
    _parent: Request,
}
// WinHTTP supports one concurrent reader and one writer. Arc keeps the handle
// tree alive until both are done. Only the UI thread writes.
unsafe impl Send for Socket {}
unsafe impl Sync for Socket {}
impl Socket {
    pub fn open(host: &str, path: &str) -> Result<Self> {
        let req = Request::new(host, path, "GET")?;
        unsafe {
            WinHttpSetOption(Some(req.request.0), WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, None).map_err(network)?;
            let status = req.send("", "")?;
            if status != 101 {
                return Err(format!("Cloud Shell WebSocket upgrade failed (HTTP {status})."));
            }
            let ws = Handle::new(WinHttpWebSocketCompleteUpgrade(req.request.0, None))?;
            Ok(Self { ws, _parent: req })
        }
    }
    pub fn send(&self, data: &str) -> Result<()> {
        let err = unsafe { WinHttpWebSocketSend(self.ws.0, WINHTTP_WEB_SOCKET_UTF8_MESSAGE_BUFFER_TYPE, Some(data.as_bytes())) };
        if err != 0 {
            return Err(format!("Cloud Shell send failed ({err})."));
        }
        Ok(())
    }
    pub fn read(&self, buffer: &mut [u8]) -> Result<Option<usize>> {
        let mut n = 0;
        let mut kind = WINHTTP_WEB_SOCKET_BUFFER_TYPE::default();
        let err = unsafe { WinHttpWebSocketReceive(self.ws.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut n, &mut kind) };
        if err != 0 {
            return Err(format!("Cloud Shell disconnected ({err}). Reopen the profile to reconnect."));
        }
        Ok((kind != WINHTTP_WEB_SOCKET_CLOSE_BUFFER_TYPE).then_some(n as usize))
    }
    pub fn shutdown(&self) {
        unsafe {
            WinHttpWebSocketShutdown(self.ws.0, 1000, None, 0);
        }
    }
}
