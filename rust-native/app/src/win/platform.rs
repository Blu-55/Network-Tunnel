//! `Platform` implementation backed by the documented Windows APIs in the
//! sibling modules. The engine only ever talks to this trait.

use super::{app_watch, apps, privilege, process, proxy, shell, shortcut, startup};
use crate::cmdline;
use crate::platform::{
    Platform, PortStatus, ProcessHandle, ProcessIdentity, ProcessInfo, ProxyState, RunningApp,
    SpawnSpec,
};
use std::io::{Read, Seek, SeekFrom};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The real Windows platform.
#[derive(Default)]
pub struct WinPlatform;

impl WinPlatform {
    pub fn new() -> Self {
        WinPlatform
    }
}

fn tails_dir() -> PathBuf {
    crate::settings::settings_dir()
}

/// Removes ANSI/VT escape sequences such as `\x1b[31m` or `\x1b]0;title\x07`.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                // CSI: parameter/intermediate bytes then one final byte @..~
                for c2 in chars.by_ref() {
                    if ('@'..='~').contains(&c2) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                // OSC: terminated by BEL or ESC backslash
                while let Some(c2) = chars.next() {
                    if c2 == '\u{07}' {
                        break;
                    }
                    if c2 == '\u{1b}' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            Some(other) => {
                chars.next();
                // Two-byte escape (e.g. ESC c); eat the final byte except '('.
                if other == '(' {
                    let _ = chars.next();
                }
            }
            None => {}
        }
    }
    out
}

fn read_tail(path: &Path, lines: usize) -> String {
    const LIMIT: u64 = 256 * 1024;
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let Ok(metadata) = file.metadata() else {
        return String::new();
    };
    let len = metadata.len().min(LIMIT);
    let mut data = Vec::with_capacity(len as usize);
    if file.seek(SeekFrom::Start(metadata.len() - len)).is_err()
        || file.take(len).read_to_end(&mut data).is_err()
    {
        return String::new();
    }
    let text = String::from_utf8_lossy(&data);
    let clean = strip_ansi(&text);
    let mut tail: Vec<&str> = clean
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect();
    if tail.len() > lines {
        tail = tail.split_off(tail.len() - lines);
    }
    tail.join("\n")
}

fn append_bounded(path: &Path, line: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    const LIMIT: u64 = 256 * 1024;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > LIMIT {
            let old = path.with_extension("log.1");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(path, &old);
        }
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {line}");
    }
}

fn tools_dir_exists(p: &Path) -> bool {
    p.join("byedpi").join("ciadpi.exe").is_file()
        || p.join("goodbyedpi").join("goodbyedpi.exe").is_file()
}

/// Release builds use only the verified embedded bundle. Debug builds can
/// select test fixtures with `NT_TOOLS` or use the development checkout.
fn find_tools_dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return crate::bundle::ensure_extracted();
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("NT_TOOLS") {
        candidates.push(PathBuf::from(v));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("tools"));
            if cfg!(debug_assertions) {
                // cargo target/<profile> lives inside the workspace; three
                // levels up is the repository root holding `vendor\tools`.
                candidates.push(
                    dir.join("..")
                        .join("..")
                        .join("..")
                        .join("vendor")
                        .join("tools"),
                );
            }
        }
    }
    if cfg!(debug_assertions) {
        // A test binary may run from the build-script OUT_DIR.
        let manifest_tools = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("vendor")
            .join("tools");
        candidates.push(manifest_tools);
    }
    if let Some(found) = candidates.into_iter().find(|p| tools_dir_exists(p)) {
        return Some(found);
    }
    // Single-file portable/installed build: the tools are embedded in the
    // executable and extracted (hash-verified, atomic, reused) per user.
    crate::bundle::ensure_extracted().filter(|p| tools_dir_exists(p))
}

fn absolute(p: &Path) -> String {
    let full = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = full.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn app_paths_lookup(exe_name: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_SZ, REG_VALUE_TYPE,
    };
    let subkey = format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{exe_name}");
    let sub_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut key = HKEY::default();
        // SAFETY: subkey is NUL-terminated and outlives the call; key is a valid out pointer.
        let rc = unsafe { RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut key) };
        if rc.0 != 0 {
            continue;
        }
        let mut ty = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        // SAFETY: open key; null value name queries the default value's size.
        let rc = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR::null(),
                None,
                Some(&mut ty),
                None,
                Some(&mut size),
            )
        };
        let mut found = None;
        if rc.0 == 0 && ty == REG_SZ && size > 2 && size <= 64 * 1024 {
            let mut buf = vec![0u8; size as usize];
            // SAFETY: buffer is writable for `size` bytes as reported.
            let rc = unsafe {
                RegQueryValueExW(
                    key,
                    PCWSTR::null(),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr()),
                    Some(&mut size),
                )
            };
            if rc.0 == 0 {
                let (words, _) = buf[..size as usize].as_chunks::<2>();
                let units: Vec<u16> = words.iter().copied().map(u16::from_le_bytes).collect();
                let s = super::from_wide(&units);
                let s = s.trim().trim_matches('"').to_string();
                if !s.is_empty() && Path::new(&s).is_file() {
                    found = Some(absolute(Path::new(&s)));
                }
            }
        }
        // SAFETY: key was opened above and is closed once.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

impl Platform for WinPlatform {
    fn read_proxy(&self) -> ProxyState {
        proxy::read()
    }

    fn apply_proxy(&self, state: &ProxyState) -> Result<(), String> {
        proxy::write(state)
    }

    fn probe_port(&self, host: &str, port: u16, timeout: Duration) -> bool {
        let host = if host.is_empty() { "127.0.0.1" } else { host };
        let addrs: Vec<SocketAddr> = match (host, port).to_socket_addrs() {
            Ok(it) => it.collect(),
            Err(_) => return false,
        };
        addrs
            .into_iter()
            .any(|addr| TcpStream::connect_timeout(&addr, timeout).is_ok())
    }

    fn port_status(&self, host: &str, port: u16) -> PortStatus {
        if self.probe_port(host, port, crate::engine::PROBE_TIMEOUT) {
            return PortStatus::Listening;
        }
        let address = if host.is_empty() { "127.0.0.1" } else { host };
        let loopback =
            address.eq_ignore_ascii_case("localhost") || address == "127.0.0.1" || address == "::1";
        if !loopback {
            return PortStatus::Free;
        }
        let bind_addr = if address == "::1" {
            format!("[{address}]:{port}")
        } else {
            format!("{address}:{port}")
        };
        match std::net::TcpListener::bind(bind_addr) {
            Ok(listener) => {
                drop(listener);
                PortStatus::Free
            }
            Err(_) => PortStatus::Blocked,
        }
    }

    fn http_probe(&self, host: &str, port: u16, timeout: Duration) -> Option<bool> {
        let url = format!("http://{host}:{port}");
        let agent = ureq::AgentBuilder::new()
            .proxy(ureq::Proxy::new(&url).ok()?)
            .timeout(timeout)
            .build();
        let res = agent
            .get("https://www.cloudflare.com/cdn-cgi/trace")
            .set("User-Agent", "NetworkTunnel")
            .call();
        Some(matches!(res, Ok(r) if r.status() == 200))
    }

    fn is_admin(&self) -> bool {
        privilege::is_admin()
    }

    fn elevate(&self, auto_on: bool) -> Result<(), String> {
        let exe =
            std::env::current_exe().map_err(|e| format!("cannot locate NetworkTunnel.exe: {e}"))?;
        let args = if auto_on { "--auto-on" } else { "" };
        shell::elevate(&exe.to_string_lossy(), args)
    }

    fn spawn(&self, spec: &SpawnSpec) -> Result<Box<dyn ProcessHandle>, String> {
        process::spawn_tool(spec.program, spec.args, spec.log_path, spec.cwd)
    }

    fn close_app_process(&self, identity: ProcessIdentity, quiet: bool) -> Result<bool, String> {
        process::close_application(identity, quiet)
    }

    fn start_app(
        &self,
        path: &str,
        args: &[String],
        aumid: Option<&str>,
    ) -> Result<Option<ProcessIdentity>, String> {
        if let Some(id) = aumid.filter(|a| !a.is_empty()) {
            match shell::activate_aumid(id, &cmdline::join_args(args)) {
                // Activation is asynchronous; Windows does not tell us which
                // process it created, so the watcher treats the new process as
                // a normal unproxied launch, matching 2.0.1.
                Ok(_) => return Ok(None),
                Err(e) => self.app_log(&format!(
                    "AUMID activation failed for {path}: {e}; falling back to executable"
                )),
            }
        }
        let cwd = Path::new(path)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        process::spawn_detached(path, args, &cwd)
    }

    fn app_processes(&self, exe_names: &[&str]) -> Vec<ProcessInfo> {
        process::processes_by_name(exe_names)
    }

    fn watch_app_windows(
        &self,
        paths: Vec<String>,
        on_window: Box<dyn Fn(ProcessInfo) + Send>,
    ) -> Option<Box<dyn Send>> {
        app_watch::AppWatch::start(paths, on_window).map(|watch| Box::new(watch) as Box<dyn Send>)
    }

    fn process_alive(&self, pid: u32) -> bool {
        process::is_alive_pid(pid)
    }

    fn file_description(&self, path: &str) -> Option<String> {
        apps::file_description(path)
    }

    fn running_apps(&self) -> Vec<RunningApp> {
        apps::running_apps()
    }

    fn is_chromium_app(&self, path: &str) -> bool {
        apps::is_chromium_app(path)
    }

    fn shortcut_paths(&self, apps: &[crate::model::AppEntry]) -> Result<Vec<String>, String> {
        shortcut::paths(apps)
    }

    fn create_shortcut(&self, app: &crate::model::AppEntry) -> Result<(), String> {
        shortcut::create(app)
    }

    fn delete_shortcuts(&self, app_path: &str) -> Result<(), String> {
        shortcut::delete(app_path)
    }

    fn shortcut_processes(&self, app_path: &str, name: &str) -> Result<Vec<ProcessInfo>, String> {
        process::shortcut_processes(app_path, name)
    }

    fn allow_app_foreground(&self, pid: u32) {
        super::window::allow_foreground(pid);
    }

    fn packaged_aumid(&self, exe_path: &str) -> Option<String> {
        apps::packaged_aumid(exe_path)
    }

    fn autostart_enabled(&self) -> bool {
        startup::enabled()
    }

    fn set_autostart(&self, enabled: bool) -> Result<(), String> {
        startup::set(enabled)?;
        if enabled {
            // Migrate the 2.0.1 behavior where "start with Windows" implied auto-connect
            // by making sure the Run entry points at --tray (not --auto-on): the setting
            // itself is controlled by AutoConnect in the UI.
        }
        Ok(())
    }

    fn tools_dir(&self) -> Option<PathBuf> {
        find_tools_dir()
    }

    fn data_file(&self, name: &str) -> PathBuf {
        tails_dir().join(name)
    }

    fn read_log_tail(&self, path: &Path, lines: usize) -> String {
        read_tail(path, lines)
    }

    fn app_log(&self, msg: &str) {
        append_bounded(&self.data_file("error.log"), msg);
    }

    fn resolve_program(&self, program: &str) -> Option<String> {
        let token = program.trim().trim_matches('"');
        if token.is_empty() {
            return None;
        }
        let p = Path::new(token);
        let has_sep = token.contains('\\') || token.contains('/') || token.contains(':');
        if has_sep {
            if p.is_file() {
                return Some(absolute(p));
            }
            if p.extension().is_none() {
                let with_exe = PathBuf::from(format!("{token}.exe"));
                if with_exe.is_file() {
                    return Some(absolute(&with_exe));
                }
            }
            return None;
        }
        // Bare name: App Paths registration, then PATH directories (never the
        // current directory implicitly, and no shell).
        let mut names = vec![token.to_string()];
        if Path::new(token).extension().is_none() {
            names.push(format!("{token}.exe"));
        }
        for name in &names {
            if let Some(found) = app_paths_lookup(name) {
                return Some(found);
            }
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                if dir.as_os_str().is_empty() {
                    continue;
                }
                for name in &names {
                    let cand = dir.join(name);
                    if cand.is_file() {
                        return Some(absolute(&cand));
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{read_tail, strip_ansi};
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn ansi_sequences_are_stripped() {
        assert_eq!(
            strip_ansi("\u{1b}[31merror\u{1b}[0m: bad\n"),
            "error: bad\n"
        );
        assert_eq!(strip_ansi("\u{1b}]0;title\u{07}text"), "text");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn large_log_keeps_the_latest_lines() {
        let mut log = tempfile::NamedTempFile::new().unwrap();
        log.as_file_mut()
            .seek(SeekFrom::Start(2 * 1024 * 1024))
            .unwrap();
        log.write_all(b"\nolder\n\x1b[31merror\x1b[0m\r\nlast\n")
            .unwrap();
        assert_eq!(read_tail(log.path(), 2), "error\nlast");
    }
}
