use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const APP_NAME: &str = "Network Tunnel";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GT_COMPAT_VERSION: &str = "3.0.5";
pub const BYEDPI_VERSION: &str = "0.17.3";
pub const GOODBYEDPI_VERSION: &str = "0.2.2";
pub const SCHEMA_VERSION: u32 = 2;

/// Safe loopback defaults for ByeDPI (matching the 2.0.1 PowerShell presets).
pub const BYEDPI_ARGS: &str =
    "-i 127.0.0.1 -p 1080 --split 1 --disorder 3+s --mod-http=h,d --auto=torst --tlsrec 1+s";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Whole,
    Apps,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub aumid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub cmd: &'static str,
    pub proxy: &'static str,
    pub admin: bool,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "GreenTunnel (proxy)",
        cmd: "green-tunnel",
        proxy: "127.0.0.1:8000",
        admin: false,
    },
    Preset {
        name: "ByeDPI (SOCKS proxy)",
        cmd: "ciadpi.exe -i 127.0.0.1 -p 1080 --split 1 --disorder 3+s --mod-http=h,d --auto=torst --tlsrec 1+s",
        proxy: "socks=127.0.0.1:1080",
        admin: false,
    },
    Preset {
        name: "GoodbyeDPI (whole PC, no proxy)",
        cmd: "goodbyedpi.exe -5 --dns-addr 1.1.1.1 --dns-port 53",
        proxy: "",
        admin: true,
    },
    Preset {
        name: "GoodbyeDPI mode 2 (whole PC)",
        cmd: "goodbyedpi.exe -6 --dns-addr 1.1.1.1 --dns-port 53",
        proxy: "",
        admin: true,
    },
    Preset {
        name: "Other proxy tool (I start it)",
        cmd: "",
        proxy: "127.0.0.1:8085",
        admin: false,
    },
];

pub fn preset(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name)
}

pub fn preset_names() -> Vec<String> {
    PRESETS.iter().map(|p| p.name.to_string()).collect()
}

/// Persisted settings. The legacy PowerShell app used PascalCase keys without a
/// schema version; reading accepts both that layout and the versioned one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "default_schema")]
    pub schema_version: u32,
    #[serde(default = "default_preset")]
    pub preset: String,
    #[serde(default = "default_cmd")]
    pub cmd: String,
    #[serde(default = "default_proxy")]
    pub proxy: String,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub restart_open: bool,
    #[serde(default)]
    pub auto_connect: bool,
    #[serde(default = "default_true")]
    pub min_tray: bool,
    #[serde(default)]
    pub exit_tray: bool,
    #[serde(default)]
    pub apps: Vec<AppEntry>,
    #[serde(default)]
    pub port_check_done: bool,
    #[serde(default)]
    pub preset_ports: BTreeMap<String, u16>,
}

fn default_schema() -> u32 {
    SCHEMA_VERSION
}
fn default_preset() -> String {
    PRESETS[0].name.to_string()
}
fn default_cmd() -> String {
    PRESETS[0].cmd.to_string()
}
fn default_proxy() -> String {
    PRESETS[0].proxy.to_string()
}
fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            schema_version: SCHEMA_VERSION,
            preset: default_preset(),
            cmd: default_cmd(),
            proxy: default_proxy(),
            mode: Mode::Whole,
            restart_open: false,
            auto_connect: false,
            min_tray: true,
            exit_tray: false,
            apps: Vec::new(),
            port_check_done: false,
            preset_ports: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn admin_required(&self) -> bool {
        preset(&self.preset).map(|p| p.admin).unwrap_or(false)
    }

    /// Adds an app entry unless the same canonical path is already listed.
    pub fn add_app(&mut self, entry: AppEntry) -> bool {
        if entry.path.is_empty() {
            return false;
        }
        if self
            .apps
            .iter()
            .any(|a| a.path.eq_ignore_ascii_case(&entry.path))
        {
            return false;
        }
        self.apps.push(entry);
        true
    }

    pub fn remove_app(&mut self, index: usize) -> bool {
        if index < self.apps.len() {
            self.apps.remove(index);
            true
        } else {
            false
        }
    }
}

/// Parses a proxy address such as `127.0.0.1:8000`, `socks=127.0.0.1:1080`,
/// `http://127.0.0.1:8000` or `socks5://127.0.0.1:1080` into host, port, and
/// a `--proxy-server` flag for Chromium/Electron apps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyAddress {
    pub host: String,
    pub port: u16,
    pub scheme: Option<String>,
}

impl ProxyAddress {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (scheme, rest) = if let Some(i) = trimmed.find("://") {
            let scheme = trimmed[..i].to_ascii_lowercase();
            if !matches!(
                scheme.as_str(),
                "http" | "https" | "socks" | "socks5" | "socks4"
            ) {
                return None;
            }
            (Some(scheme), &trimmed[i + 3..])
        } else if let Some(stripped) = trimmed.strip_prefix("socks=") {
            (Some("socks5".to_string()), stripped)
        } else {
            (None, trimmed)
        };
        let rest = rest.trim_end_matches('/');
        let (host, port_str) = split_host_port(rest)?;
        let port: u16 = port_str.parse().ok()?;
        if port == 0 {
            return None;
        }
        Some(ProxyAddress {
            host: host.to_string(),
            port,
            scheme,
        })
    }

    pub fn is_loopback(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost")
            || self.host == "127.0.0.1"
            || self.host == "::1"
    }

    /// Selected-apps mode injects `--proxy-server` into Chromium apps, which the
    /// spec limits to loopback proxy hosts (so LAN/remote proxies never turn the
    /// app-routing feature into an open proxy relay).
    pub fn apps_mode_capable(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost") || self.host == "127.0.0.1"
    }

    /// Mirrors `Get-ProxyFlag` in 2.0.1: socks=... becomes socks5://, existing
    /// schemes are kept, bare host:port defaults to http://.
    pub fn chromium_flag(&self) -> String {
        let scheme = match self.scheme.as_deref() {
            Some("socks") | Some("socks5") => "socks5",
            Some("socks4") => "socks4",
            Some("https") => "https",
            Some(other) => other,
            None => "http",
        };
        format!("--proxy-server={scheme}://{}:{}", self.host, self.port)
    }

    /// Value written to WinINet ProxyServer for whole-PC mode (keeps the user's
    /// original form, e.g. `127.0.0.1:8000` or `socks=127.0.0.1:1080`).
    pub fn wininet_server(&self) -> String {
        match self.scheme.as_deref() {
            Some("socks") | Some("socks5") => format!("socks={}:{}", self.host, self.port),
            Some("socks4") => format!("socks={}:{}", self.host, self.port),
            Some("https") => format!("https={}:{}", self.host, self.port),
            Some("http") => format!("{}:{}", self.host, self.port),
            _ => format!("{}:{}", self.host, self.port),
        }
    }
}

fn split_host_port(rest: &str) -> Option<(&str, &str)> {
    if let Some(inner) = rest.strip_prefix('[') {
        let end = inner.find(']')?;
        let host = &inner[..end];
        let after = &inner[end + 1..];
        let port = after.strip_prefix(':')?;
        if host.is_empty() || port.is_empty() {
            return None;
        }
        return Some((host, port));
    }
    let idx = rest.rfind(':')?;
    let host = &rest[..idx];
    let port = &rest[idx + 1..];
    if host.is_empty() || port.is_empty() {
        return None;
    }
    Some((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proxy_formats() {
        let a = ProxyAddress::parse("127.0.0.1:8000").unwrap();
        assert_eq!(
            (a.host.as_str(), a.port, a.scheme.as_deref()),
            ("127.0.0.1", 8000, None)
        );
        assert_eq!(a.chromium_flag(), "--proxy-server=http://127.0.0.1:8000");
        assert_eq!(a.wininet_server(), "127.0.0.1:8000");

        let b = ProxyAddress::parse("socks=127.0.0.1:1080").unwrap();
        assert_eq!(b.chromium_flag(), "--proxy-server=socks5://127.0.0.1:1080");
        assert_eq!(b.wininet_server(), "socks=127.0.0.1:1080");

        let c = ProxyAddress::parse("socks5://localhost:1080").unwrap();
        assert_eq!(c.chromium_flag(), "--proxy-server=socks5://localhost:1080");
        assert!(c.is_loopback());

        assert!(ProxyAddress::parse("").is_none());
        assert!(ProxyAddress::parse("127.0.0.1").is_none());
        assert!(ProxyAddress::parse("127.0.0.1:0").is_none());
        assert!(ProxyAddress::parse("127.0.0.1:70000").is_none());
        assert!(ProxyAddress::parse("ftp://127.0.0.1:21").is_none());
    }

    #[test]
    fn presets_present_and_admin_flags() {
        assert_eq!(PRESETS.len(), 5);
        assert!(!preset("GreenTunnel (proxy)").unwrap().admin);
        assert!(preset("GoodbyeDPI (whole PC, no proxy)").unwrap().admin);
        assert!(preset("GoodbyeDPI mode 2 (whole PC)").unwrap().admin);
    }
}
