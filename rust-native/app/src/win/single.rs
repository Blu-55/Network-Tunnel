//! Single-instance guard and the small IPC that goes with it.
//!
//! A named mutex in the user's session (`Local\...`) elects the first
//! process. Later processes do not start a second engine or tray icon; they
//! send a SHOW or LAUNCH request over a local, per-session named pipe.

use super::wide;

use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_MODE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};

const MUTEX_NAME: &str = "Local\\NetworkTunnel_SingleInstance";
/// Fixed, tiny request understood by the running instance.
const SHOW_MESSAGE: &[u8] = b"SHOW";
const LAUNCH_PREFIX: &[u8] = b"LAUNCH\0";
/// Longest request the pipe server will read; anything else is ignored.
const MAX_REQUEST: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Show,
    Launch(String),
}

pub fn valid_launch_path(path: &str) -> bool {
    let exe = std::path::Path::new(path);
    path.len() <= MAX_REQUEST - LAUNCH_PREFIX.len()
        && !path.contains(['\0', '"', '\r', '\n'])
        && exe.is_absolute()
        && exe
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
}

fn parse_request(bytes: &[u8]) -> Option<Request> {
    if bytes == SHOW_MESSAGE {
        return Some(Request::Show);
    }
    let path = std::str::from_utf8(bytes.strip_prefix(LAUNCH_PREFIX)?).ok()?;
    valid_launch_path(path).then(|| Request::Launch(path.to_owned()))
}

pub struct InstanceGuard {
    handle: HANDLE,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: handle is owned by this guard and valid until closed here.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Returns `Some(guard)` when this is the only instance, `None` when another
/// instance already holds the mutex.
pub fn acquire() -> Option<InstanceGuard> {
    let name = wide(MUTEX_NAME);
    // SAFETY: name is NUL-terminated; no security attributes needed.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.ok()?;
    // SAFETY: GetLastError is thread-local and has no preconditions.
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already {
        // SAFETY: handle is owned here; the other instance owns the mutex object.
        unsafe {
            let _ = CloseHandle(handle);
        }
        None
    } else {
        Some(InstanceGuard { handle })
    }
}

/// Pipe name scoped to the current logon session, e.g.
/// `\\.\pipe\NetworkTunnel_Show_1`.
fn pipe_name() -> String {
    let mut session = 0u32;
    // SAFETY: GetCurrentProcessId has no preconditions and `session` is a
    // valid out pointer for ProcessIdToSessionId.
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_ok();
    format!(
        r"\\.\pipe\NetworkTunnel_Show_{}",
        if ok { session } else { 0 }
    )
}

/// Tells the running instance to show and focus its window. Returns `false`
/// when no instance is listening (for example while it is still starting).
pub fn notify_existing(request: &Request) -> bool {
    let payload;
    let bytes = match request {
        Request::Show => SHOW_MESSAGE,
        Request::Launch(path) if valid_launch_path(path) => {
            payload = [LAUNCH_PREFIX, path.as_bytes()].concat();
            &payload
        }
        Request::Launch(_) => return false,
    };
    let name = wide(&pipe_name());
    // SAFETY: name is NUL-terminated. Opening an existing local pipe only
    // returns once the server has an instance waiting (or fails immediately
    // when none exists), so a second launch never hangs. Share mode 0 gives
    // this client exclusive use of the single server instance.
    let handle = match unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    } {
        Ok(h) => h,
        Err(_) => return false,
    };
    let mut server_pid = 0;
    // SAFETY: `handle` is the connected client pipe and `server_pid` is writable.
    if unsafe { GetNamedPipeServerProcessId(handle, &mut server_pid) }.is_ok() {
        super::window::allow_foreground(server_pid);
    }
    let mut written = 0u32;
    // SAFETY: handle is a valid pipe client handle opened for writing;
    // `bytes` is bounded and `written` is a valid out pointer.
    let ok = unsafe { WriteFile(handle, Some(bytes), Some(&mut written), None) }.is_ok()
        && written as usize == bytes.len();
    // SAFETY: handle is owned here and closed exactly once. Closing flushes
    // the written bytes before the server reads them.
    unsafe {
        let _ = CloseHandle(handle);
    }
    ok
}

/// Runs the request listener for the life of the process.
pub fn spawn_listener(on_request: impl Fn(Request) + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("nt-single-ipc".to_string())
        .spawn(move || serve(&on_request));
}

fn serve(on_request: &dyn Fn(Request)) {
    let name = wide(&pipe_name());
    loop {
        // SAFETY: name is NUL-terminated, Windows applies its default ACL,
        // and the remote-client flag restricts connections to this machine.
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                MAX_REQUEST as u32,
                MAX_REQUEST as u32,
                0,
                None,
            )
        };
        if pipe.is_invalid() {
            std::thread::sleep(std::time::Duration::from_millis(250));
            continue;
        }
        // SAFETY: `pipe` is a valid pipe handle. ERROR_PIPE_CONNECTED means
        // the client connected before this call and the pipe is ready to read.
        let connected = match unsafe { ConnectNamedPipe(pipe, None) } {
            Ok(()) => true,
            Err(e) => e.code() == HRESULT::from_win32(ERROR_PIPE_CONNECTED.0),
        };
        if connected {
            let mut buf = [0u8; MAX_REQUEST];
            let mut got = 0u32;
            // SAFETY: `pipe` is connected and `buf` is a valid writable buffer
            // of MAX_REQUEST bytes, so at most that many bytes are read.
            let read_ok = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut got), None) }.is_ok();
            if read_ok {
                if let Some(request) = parse_request(&buf[..got as usize]) {
                    on_request(request);
                }
            }
            // SAFETY: `pipe` is our connected server handle.
            let _ = unsafe { DisconnectNamedPipe(pipe) };
        }
        // SAFETY: `pipe` is owned here; every path closes it exactly once.
        unsafe {
            let _ = CloseHandle(pipe);
        }
        // If the pipe could not be connected (for example the name was busy
        // for a moment), leave a short pause before trying again.
        if !connected {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_launch_messages_are_rejected() {
        for message in [
            &b"LAUNCH\0"[..],
            b"LAUNCH\0relative.exe",
            b"LAUNCH\0C:\\brave.exe\0--extra",
            b"LAUNCH\0C:\\brave.exe --extra",
            b"LAUNCH\0C:\\\xff.exe",
            b"SHOW\0",
        ] {
            assert_eq!(parse_request(message), None);
        }
        assert!(!valid_launch_path(&format!(
            "C:\\{}.exe",
            "a".repeat(MAX_REQUEST)
        )));
    }
}
