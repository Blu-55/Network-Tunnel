//! Small reviewed wrappers around documented Windows APIs.
//!
//! Every `unsafe` block lives in one of these modules (or in the installer's
//! single shortcut/unzip helper) and is limited to calling the Win32 API named
//! in its `SAFETY` comment. No other part of the runtime uses `unsafe`.

mod app_watch;
pub mod apps;
pub mod dialog;
pub mod icon;
pub mod platform;
pub mod privilege;
pub mod process;
pub mod proxy;
pub mod shell;
mod shortcut;
mod shortcut_icon;
pub mod single;
pub mod startup;
pub mod tray;
pub mod window;

/// NUL-terminated UTF-16 for `*W` API calls.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decodes a NUL-terminated UTF-16 buffer.
pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}
