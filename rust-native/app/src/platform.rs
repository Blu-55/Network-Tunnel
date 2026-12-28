//! The boundary between the engine state machine and Windows.
//!
//! `Platform` covers every side effect the engine needs: proxy snapshot/write,
//! port probing, process launch/termination, app discovery and elevation.
//! Tests implement it with an in-memory mock (`tests` in `engine.rs`), so all
//! state-machine behaviour can be exercised without touching Windows.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One registry value exactly as stored: type plus raw bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegValue {
    pub ty: u32,
    pub data: Vec<u8>,
}

pub const REG_SZ_TYPE: u32 = 1;
pub const REG_EXPAND_SZ_TYPE: u32 = 2;
pub const REG_DWORD_TYPE: u32 = 4;

impl RegValue {
    pub fn dword(v: u32) -> Self {
        RegValue {
            ty: REG_DWORD_TYPE,
            data: v.to_le_bytes().to_vec(),
        }
    }

    pub fn sz(s: &str) -> Self {
        let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        let mut data = Vec::with_capacity(units.len() * 2);
        for u in units {
            data.extend_from_slice(&u.to_le_bytes());
        }
        RegValue {
            ty: REG_SZ_TYPE,
            data,
        }
    }

    pub fn as_dword(&self) -> Option<u32> {
        if self.ty == REG_DWORD_TYPE && self.data.len() >= 4 {
            Some(u32::from_le_bytes([
                self.data[0],
                self.data[1],
                self.data[2],
                self.data[3],
            ]))
        } else {
            None
        }
    }

    pub fn as_string(&self) -> Option<String> {
        if self.ty != REG_SZ_TYPE && self.ty != REG_EXPAND_SZ_TYPE {
            return None;
        }
        let (words, _) = self.data.as_chunks::<2>();
        let units: Vec<u16> = words.iter().copied().map(u16::from_le_bytes).collect();
        let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        Some(String::from_utf16_lossy(&units[..len]))
    }
}

/// Snapshot of the WinINet proxy values. `None` means the value did not exist;
/// existing values keep their exact registry type and bytes so restore is exact.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProxyState {
    pub enable: Option<RegValue>,
    pub server: Option<RegValue>,
}

impl ProxyState {
    /// Builds a state from logical values (used by tests and by sanitized baselines).
    pub fn with_values(enable: Option<u32>, server: Option<&str>) -> Self {
        ProxyState {
            enable: enable.map(RegValue::dword),
            server: server.map(RegValue::sz),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enable.as_ref().and_then(|v| v.as_dword()) == Some(1)
    }

    pub fn enable_dword(&self) -> Option<u32> {
        self.enable.as_ref().and_then(|v| v.as_dword())
    }

    pub fn server_text(&self) -> Option<String> {
        self.server.as_ref().and_then(|v| v.as_string())
    }

    /// The proxy enabled by Network Tunnel for a whole-PC session.
    pub fn active_proxy(server: &str) -> Self {
        ProxyState::with_values(Some(1), Some(server))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub created: u64,
    pub exe_path: String,
    pub command_line: String,
}

/// Process IDs can be reused while a confirmation dialog is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub created: u64,
}

impl ProcessInfo {
    pub fn identity(&self) -> ProcessIdentity {
        ProcessIdentity {
            pid: self.pid,
            created: self.created,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningApp {
    pub path: String,
    pub label: String,
    pub name: String,
}

pub struct SpawnSpec<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub log_path: &'a Path,
    pub cwd: &'a Path,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortStatus {
    Free,
    Listening,
    Blocked,
}

/// Handle to a started child process (a Job Object on Windows).
pub trait ProcessHandle: Send {
    fn is_alive(&self) -> bool;
    /// Terminates the process and its whole child tree. Idempotent.
    fn kill(&mut self);
}

pub trait Platform: Send + Sync {
    fn read_proxy(&self) -> ProxyState;
    /// Writes the exact state (value/absence and type per value) and notifies WinINet.
    fn apply_proxy(&self, state: &ProxyState) -> Result<(), String>;
    /// TCP connect probe to a loopback proxy port.
    fn probe_port(&self, host: &str, port: u16, timeout: Duration) -> bool;
    fn port_status(&self, host: &str, port: u16) -> PortStatus;
    /// Informational HTTPS request through an HTTP proxy. `None` = not testable
    /// (SOCKS proxies) or unsupported.
    fn http_probe(&self, host: &str, port: u16, timeout: Duration) -> Option<bool> {
        let _ = (host, port, timeout);
        None
    }
    fn is_admin(&self) -> bool;
    /// Starts an elevated copy of the app with `--auto-on`; `Err` when the UAC
    /// prompt was cancelled or failed.
    fn elevate(&self, auto_on: bool) -> Result<(), String>;
    fn spawn(&self, spec: &SpawnSpec) -> Result<Box<dyn ProcessHandle>, String>;
    /// Closes the same process that was inspected, then terminates its tree if needed.
    /// Returns false if the process had already exited or the PID was reused.
    fn close_app_process(&self, identity: ProcessIdentity, quiet: bool) -> Result<bool, String>;
    /// Starts a user application again, using AUMID activation for Store apps.
    fn start_app(
        &self,
        path: &str,
        args: &[String],
        aumid: Option<&str>,
    ) -> Result<Option<ProcessIdentity>, String>;
    /// Candidate processes with one of the selected executable base names.
    fn app_processes(&self, exe_names: &[&str]) -> Vec<ProcessInfo>;
    /// Watches for the first windows of selected applications. Dropping the
    /// returned handle stops delivery. Platforms without notifications poll instead.
    fn watch_app_windows(
        &self,
        _paths: Vec<String>,
        _on_window: Box<dyn Fn(ProcessInfo) + Send>,
    ) -> Option<Box<dyn Send>> {
        None
    }
    fn process_alive(&self, pid: u32) -> bool;
    fn file_description(&self, path: &str) -> Option<String>;
    fn running_apps(&self) -> Vec<RunningApp>;
    fn is_chromium_app(&self, path: &str) -> bool;

    fn shortcut_paths(&self, _apps: &[crate::model::AppEntry]) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    fn create_shortcut(&self, _app: &crate::model::AppEntry) -> Result<(), String> {
        Err("Desktop shortcuts are unavailable.".into())
    }

    fn delete_shortcuts(&self, _app_path: &str) -> Result<(), String> {
        Ok(())
    }

    fn shortcut_processes(&self, app_path: &str, name: &str) -> Result<Vec<ProcessInfo>, String> {
        Ok(self
            .app_processes(&[name])
            .into_iter()
            .filter(|p| same_path(&p.exe_path, app_path))
            .collect())
    }

    fn allow_app_foreground(&self, _pid: u32) {}
    fn packaged_aumid(&self, exe_path: &str) -> Option<String>;
    fn autostart_enabled(&self) -> bool;
    fn set_autostart(&self, enabled: bool) -> Result<(), String>;
    /// Directory containing the bundled `byedpi\` and `goodbyedpi\` folders.
    fn tools_dir(&self) -> Option<PathBuf>;
    /// `%APPDATA%\NetworkTunnel\<name>`.
    fn data_file(&self, name: &str) -> PathBuf;
    /// Last `lines` non-empty lines of a UTF-8 log file (ANSI escapes stripped).
    fn read_log_tail(&self, path: &Path, lines: usize) -> String;
    /// Appends to the bounded application log.
    fn app_log(&self, msg: &str);
    /// Resolves a user-typed executable token to an absolute path without a
    /// shell or current-directory lookup (full path, DLL search, App Paths).
    fn resolve_program(&self, program: &str) -> Option<String>;
}

/// All loopback `host:port` proxies mentioned in a WinINet `ProxyServer` value
/// (e.g. `127.0.0.1:8000`, `socks=127.0.0.1:1080;http=127.0.0.1:8000`).
pub fn loopback_ports(server: &str) -> Vec<u16> {
    let lower = server.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut ports = Vec::new();
    for needle in ["127.0.0.1:", "localhost:"] {
        let mut from = 0usize;
        while let Some(pos) = lower[from..].find(needle) {
            let start = from + pos + needle.len();
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() && end - start < 5 {
                end += 1;
            }
            if end > start {
                if let Ok(port) = lower[start..end].parse::<u16>() {
                    if port > 0 && !ports.contains(&port) {
                        ports.push(port);
                    }
                }
            }
            from = start;
        }
    }
    ports
}

/// Mirrors `Test-DeadLoopbackProxy`: true only when the value mentions at least
/// one loopback proxy and nothing is listening on any of them. A configured
/// proxy that points at a healthy server (loopback or not) is never "dead", so
/// it is never disabled by the stale-proxy repair.
pub fn is_dead_loopback_proxy(server: &str, mut probe: impl FnMut(u16) -> bool) -> bool {
    let ports = loopback_ports(server);
    if ports.is_empty() {
        return false;
    }
    !ports.into_iter().any(&mut probe)
}

/// Strips the WinINet `socks=` prefix (the address part used for comparisons
/// and port extraction).
pub fn proxy_addr(proxy: &str) -> String {
    let p = proxy.trim();
    if let Some(rest) = p.strip_prefix("socks=") {
        rest.trim().to_string()
    } else {
        p.to_string()
    }
}

/// Best-effort canonical form for path comparisons: canonicalize when the file
/// exists, drop the `\\?\` verbatim prefix, normalize slashes, lowercase.
pub fn canonical_path(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    let canon = std::fs::canonicalize(trimmed).unwrap_or_else(|_| PathBuf::from(trimmed));
    let mut s = canon.to_string_lossy().into_owned();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped.to_string();
    }
    s.replace('/', "\\").to_ascii_lowercase()
}

/// True when two paths refer to the same file (canonical when possible,
/// case-insensitive, forward/back slashes equivalent).
pub fn same_path(a: &str, b: &str) -> bool {
    if a.trim().is_empty() || b.trim().is_empty() {
        return false;
    }
    if a.replace('/', "\\")
        .eq_ignore_ascii_case(&b.replace('/', "\\"))
    {
        return true;
    }
    canonical_path(a) == canonical_path(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_ports_are_extracted_from_wininet_forms() {
        assert_eq!(loopback_ports("127.0.0.1:8000"), vec![8000]);
        assert_eq!(loopback_ports("socks=127.0.0.1:1080"), vec![1080]);
        assert_eq!(
            loopback_ports("http=127.0.0.1:8000;socks=localhost:1080"),
            vec![8000, 1080]
        );
        assert!(loopback_ports("10.0.0.5:3128").is_empty());
        assert!(loopback_ports("").is_empty());
    }

    #[test]
    fn dead_loopback_detection_never_touches_healthy_or_remote_proxies() {
        assert!(is_dead_loopback_proxy("127.0.0.1:8000", |_| false));
        assert!(!is_dead_loopback_proxy("127.0.0.1:8000", |p| p == 8000));
        assert!(!is_dead_loopback_proxy("10.0.0.5:3128", |_| false));
        assert!(!is_dead_loopback_proxy(
            "http=127.0.0.1:8000;socks=localhost:1080",
            |p| p == 1080
        ));
    }

    #[test]
    fn proxy_address_strips_socks_prefix() {
        assert_eq!(proxy_addr("socks=127.0.0.1:1080"), "127.0.0.1:1080");
        assert_eq!(proxy_addr("127.0.0.1:8000"), "127.0.0.1:8000");
    }

    #[test]
    fn registry_values_keep_type_and_roundtrip() {
        let s = RegValue::sz("127.0.0.1:8000");
        assert_eq!(s.ty, REG_SZ_TYPE);
        assert_eq!(s.as_string().as_deref(), Some("127.0.0.1:8000"));
        let d = RegValue::dword(1);
        assert_eq!(d.as_dword(), Some(1));
        assert!(d.as_string().is_none());
        let custom = RegValue {
            ty: REG_EXPAND_SZ_TYPE,
            data: RegValue::sz("%LOCALAPPDATA%\\x").data,
        };
        assert_eq!(custom.as_string().as_deref(), Some("%LOCALAPPDATA%\\x"));
    }

    #[test]
    fn proxy_state_exposes_semantics_and_serializes() {
        let st = ProxyState::with_values(Some(1), Some("socks=127.0.0.1:1080"));
        assert!(st.enabled());
        assert_eq!(st.server_text().as_deref(), Some("socks=127.0.0.1:1080"));
        let json = serde_json::to_string(&st).unwrap();
        let back: ProxyState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, st);
        assert!(!ProxyState::default().enabled());
    }

    #[test]
    fn missing_and_present_values_are_distinct() {
        let missing = ProxyState::default();
        let disabled = ProxyState::with_values(Some(0), None);
        assert_ne!(missing, disabled);
        assert_ne!(missing.enable, disabled.enable);
    }
}
