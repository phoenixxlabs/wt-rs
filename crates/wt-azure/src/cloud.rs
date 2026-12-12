//! Azure public cloud only. The account and sign-in lifecycle belong to Azure CLI.
use crate::{http, Result};
use serde_json::Value;
use std::{path::PathBuf, process::Command};

const ARM: &str = "management.azure.com";
const SETTINGS: &str = "/providers/Microsoft.Portal/userSettings/cloudconsole?api-version=2025-09-01-preview";
const CONSOLE: &str = "/providers/Microsoft.Portal/consoles/default?api-version=2025-09-01-preview";
const SETUP: &str = "Set up Azure Cloud Shell at https://shell.azure.com, then reopen this profile.";

fn cli() -> Result<PathBuf> {
    let dirs = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|p| PathBuf::from(p).join(r"Microsoft SDKs\Azure\CLI2\wbin"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let local = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(r"Programs\AzureCLI-2.94.1\bin"));
    dirs.chain(std::env::split_paths(&path))
        .chain(local)
        .filter(|p| p.is_absolute())
        .flat_map(|p| [p.join("az.exe"), p.join("az.cmd")])
        .find(|p| p.is_file())
        .ok_or_else(|| "Install Microsoft Azure CLI for Windows, run az login and restart wt-rs.".into())
}
pub fn check() -> Result<()> {
    let path = cli()?;
    println!("Found Azure CLI at {}. No sign-in or network checks performed.", path.display());
    Ok(())
}
pub fn install_cli() -> Result<PathBuf> {
    if let Ok(path) = cli() {
        return Ok(path);
    }
    let system = std::env::var_os("SystemRoot").ok_or("Windows installation directory unavailable.")?;
    let status = Command::new(PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", include_str!("install-cli.ps1")])
        .status()
        .map_err(|e| format!("Could not start Azure CLI setup: {e}"))?;
    if !status.success() {
        return Err("Azure CLI setup failed. Check your connection or install Microsoft Azure CLI manually.".into());
    }
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(windows::core::w!("Environment").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
    cli()
}
fn access() -> Result<String> {
    let path = install_cli()?;
    let account = Command::new(&path)
        .current_dir(path.parent().unwrap())
        .args(["account", "show", "--output", "none", "--only-show-errors"])
        .output()
        .map_err(|_| "Could not launch Azure CLI. Check az version.")?;
    if !account.status.success() {
        eprintln!("Sign in with Microsoft Azure CLI and select a subscription to continue.");
        let login =
            Command::new(&path).current_dir(path.parent().unwrap()).arg("login").status().map_err(|_| "Could not start az login.")?;
        if !login.success() {
            return Err("Azure CLI sign-in did not complete. Run az login and reopen this profile.".into());
        }
    }
    let result = Command::new(&path)
        .current_dir(path.parent().unwrap())
        .args([
            "account",
            "get-access-token",
            "--resource",
            "https://management.azure.com/",
            "--query",
            "accessToken",
            "--output",
            "tsv",
            "--only-show-errors",
        ])
        .output()
        .map_err(|_| "Could not launch Azure CLI. Check az version.")?;
    let token = String::from_utf8(result.stdout).map_err(|_| "Unexpected Azure CLI output.")?;
    let token = token.trim();
    if !result.status.success() || token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Run az login in a local terminal and select an Azure public cloud subscription before reconnecting.".into());
    }
    Ok(token.to_owned())
}

fn component(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
#[derive(Debug)]
struct Endpoint {
    host: String,
    base: String,
}
impl Endpoint {
    fn parse(url: &str) -> Result<Self> {
        let invalid = "Unsupported Cloud Shell endpoint. Only Azure public cloud is supported.";
        let url = url.strip_prefix("https://").ok_or(invalid)?;
        let (host, path) = url.split_once('/').unwrap_or((url, ""));
        if !host.split('.').all(component) || !(host.ends_with(".console.azure.com") || host.ends_with(".servicebus.windows.net")) {
            return Err(invalid.into());
        }
        let path = path.trim_end_matches('/');
        if !path.is_empty() && !path.split('/').all(component) {
            return Err(invalid.into());
        }
        let base = if path.is_empty() { "/".into() } else { format!("/{path}/") };
        Ok(Self { host: host.into(), base })
    }
    fn socket(&self, terminal: &Value, id: &str) -> Result<(String, String)> {
        if !component(id) {
            return Err("Invalid Azure terminal identifier.".into());
        }
        if self.host.ends_with(".servicebus.windows.net") {
            let invalid = "Invalid Azure relay address.";
            let relay = terminal["socketUri"].as_str().and_then(|s| s.strip_prefix("wss://")).ok_or(invalid)?;
            let (host, path) = relay.split_once('/').ok_or(invalid)?;
            let (channel, _) = path.split_once("//").ok_or(invalid)?;
            if !host.ends_with(".servicebus.windows.net") || !host.split('.').all(component) || !component(channel) {
                return Err(invalid.into());
            }
            Ok((host.into(), format!("/$hc/{channel}/terminals/{id}")))
        } else {
            Ok((self.host.clone(), format!("{}terminals/{id}", self.base)))
        }
    }
}

pub type Size = (i16, i16);
fn dimensions((cols, rows): Size) -> String {
    format!("cols={cols}&rows={rows}&version=2019-01-01")
}
fn shell_name(s: &str) -> Result<&'static str> {
    match s.to_ascii_lowercase().as_str() {
        "bash" => Ok("bash"),
        "powershell" | "pwsh" => Ok("pwsh"),
        _ => Err("Choose bash or pwsh.".into()),
    }
}
pub struct Terminal {
    endpoint: Endpoint,
    id: String,
    token: String,
}
impl Terminal {
    pub fn connect(shell: Option<&str>, size: Size) -> Result<(Self, http::Socket)> {
        let shell = shell.map(shell_name).transpose()?;
        let token = access()?;
        let (ep, id, (host, path)) =
            Self::provision(shell, size, |host, path, verb, body, referer| http::json(host, path, verb, body, &token, referer))?;
        let ws = http::Socket::open(&host, &path)?;
        Ok((Self { endpoint: ep, id, token }, ws))
    }

    fn provision(
        shell: Option<&str>,
        size: Size,
        mut request: impl FnMut(&str, &str, &str, &str, Option<&str>) -> Result<Value>,
    ) -> Result<(Endpoint, String, (String, String))> {
        let settings = request(ARM, SETTINGS, "GET", "", None)?;
        if !settings["properties"].is_object() {
            return Err(SETUP.into());
        }
        let preferred = settings["properties"]["preferredShellType"].as_str().unwrap_or("pwsh");
        let shell = match shell {
            Some(s) => s,
            None => shell_name(preferred)?,
        };
        println!("Opening Azure Cloud Shell ({shell})...");
        let info = request(ARM, CONSOLE, "PUT", r#"{"properties":{"osType":"linux"}}"#, None)?;
        let ep = Endpoint::parse(info["properties"]["uri"].as_str().ok_or(SETUP)?)?;
        let path = format!("{}terminals?{}&shell={shell}", ep.base, dimensions(size));
        let url = format!("https://{}{}", ep.host, ep.base);
        let response = request(&ep.host, &path, "POST", "{}", Some(&url))?;
        let id = response["id"].as_str().ok_or("No Cloud Shell terminal returned.")?;
        let (host, path) = ep.socket(&response, id)?;
        Ok((ep, id.into(), (host, path)))
    }

    pub fn resize(&self, size: Size) -> Result<()> {
        let ep = &self.endpoint;
        let path = format!("{}terminals/{}/size?{}", ep.base, self.id, dimensions(size));
        http::json(&ep.host, &path, "POST", "", &self.token, None)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provision_uses_preference_and_current_dimensions() {
        let mut calls = 0;
        let (_, id, (host, path)) = Terminal::provision(None, (120, 30), |host, path, verb, body, referer| {
            calls += 1;
            match calls {
                1 => {
                    assert_eq!((host, path, verb), (ARM, SETTINGS, "GET"));
                    Ok(serde_json::json!({"properties":{"preferredShellType":"Bash"}}))
                }
                2 => {
                    assert_eq!((host, path, verb), (ARM, CONSOLE, "PUT"));
                    assert!(body.contains("linux"));
                    Ok(serde_json::json!({"properties":{"uri":"https://region.console.azure.com"}}))
                }
                3 => {
                    assert_eq!(host, "region.console.azure.com");
                    assert_eq!(referer, Some("https://region.console.azure.com/"));
                    assert_eq!(verb, "POST");
                    assert_eq!(path, "/terminals?cols=120&rows=30&version=2019-01-01&shell=bash");
                    Ok(serde_json::json!({"id":"session-id"}))
                }
                _ => panic!("extra request"),
            }
        })
        .unwrap();
        assert_eq!(host, "region.console.azure.com");
        assert_eq!(id, "session-id");
        assert_eq!(path, "/terminals/session-id");
    }

    #[test]
    fn no_console_request_without_settings() {
        assert_eq!(
            Terminal::provision(None, (80, 25), |_, _, method, _, _| {
                assert_eq!(method, "GET");
                Ok(Value::Null)
            })
            .unwrap_err(),
            SETUP
        );
    }

    #[test]
    fn endpoint_stays_on_azure() {
        for bad in [
            "http://a.console.azure.com",
            "https://a.console.azure.com.other.org",
            "https://example.org@a.console.azure.com",
            "https://a.console.azure.com/../",
            "https://a.console.azure.com/?next=foo",
            "https://a.console.azure.com:80",
        ] {
            assert!(Endpoint::parse(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn direct_and_relay_paths() {
        let ep = Endpoint::parse("https://west.console.azure.com/shell/").unwrap();
        assert_eq!(ep.socket(&Value::Null, "abc-123").unwrap().1, "/shell/terminals/abc-123");
        assert!(ep.socket(&Value::Null, "a/b").is_err());
        let relay = Endpoint::parse("https://west.servicebus.windows.net/cc-123").unwrap();
        assert_eq!(
            relay.socket(&serde_json::json!({"socketUri":"wss://west.servicebus.windows.net/cc-123//xyz"}), "xyz").unwrap().1,
            "/$hc/cc-123/terminals/xyz"
        );
    }
    #[test]
    fn shell_and_resize_parameters() {
        assert_eq!(shell_name("PowerShell").unwrap(), "pwsh");
        assert_eq!(shell_name("Bash").unwrap(), "bash");
        assert!(shell_name("bash&extra").is_err());
        assert_eq!(dimensions((120, 32)), "cols=120&rows=32&version=2019-01-01");
    }
}
