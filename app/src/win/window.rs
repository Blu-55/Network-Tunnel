//! Small window helpers: bringing an existing instance to the front and
//! validating saved window bounds against the current display layout.

use super::wide;
use crate::windows_shortcuts::{set_string_property, DESKTOP_APP_ID};
use raw_window_handle::RawWindowHandle;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONULL,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand,
    PKEY_AppUserModel_RelaunchDisplayNameResource, PKEY_AppUserModel_RelaunchIconResource,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
    SW_SHOW,
};

pub const MAIN_WINDOW_TITLE: &str = "Network Tunnel";

/// Called before creating any window so Explorer does not group this process
/// under the badged browser shortcut that invoked it.
pub fn set_taskbar_identity() -> windows::core::Result<()> {
    let app_id = wide(DESKTOP_APP_ID);
    // SAFETY: the application ID is NUL-terminated and lives through the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(app_id.as_ptr())) }
}

pub(crate) fn set_window_identity(
    window: raw_window_handle::WindowHandle<'_>,
) -> windows::core::Result<()> {
    let RawWindowHandle::Win32(handle) = window.as_raw() else {
        return Ok(());
    };
    let exe = std::env::current_exe().map_err(windows::core::Error::from)?;
    let exe = exe.display();
    // SAFETY: window is borrowed from eframe's live native window.
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreForWindow(HWND(handle.hwnd.get() as *mut _))? };
    set_string_property(
        &store,
        &PKEY_AppUserModel_RelaunchCommand,
        &format!("\"{exe}\""),
    )?;
    set_string_property(
        &store,
        &PKEY_AppUserModel_RelaunchDisplayNameResource,
        &format!("@{exe},-101"),
    )?;
    set_string_property(
        &store,
        &PKEY_AppUserModel_RelaunchIconResource,
        &format!("{exe},-1"),
    )?;
    // Windows refreshes the taskbar group when its window AppUserModelID is set.
    set_string_property(&store, &PKEY_AppUserModel_ID, DESKTOP_APP_ID)
}

pub(super) fn allow_foreground(pid: u32) {
    if pid != 0 && pid != u32::MAX {
        // SAFETY: grant permission only to the named process. Windows can
        // refuse if this launch did not originate from foreground input.
        let _ = unsafe { AllowSetForegroundWindow(pid) };
    }
}

/// Shows the main window of a running instance (even if it is hidden in the
/// tray) and brings it to the foreground. Returns `false` when no main window
/// exists yet (for example while the first instance is still starting).
pub fn show_main_window() -> bool {
    let title = wide(MAIN_WINDOW_TITLE);
    // SAFETY: title is NUL-terminated; FindWindowW returns a borrowed HWND.
    let Ok(hwnd) = (unsafe { FindWindowW(None, PCWSTR(title.as_ptr())) }) else {
        return false;
    };
    if hwnd.0.is_null() {
        return false;
    }
    // SAFETY: hwnd was returned by FindWindowW; ShowWindow/IsIconic/
    // SetForegroundWindow only send window messages.
    unsafe {
        let cmd = if IsIconic(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindow(hwnd, cmd);
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

pub fn main_window_handle() -> Option<HWND> {
    let title = wide(MAIN_WINDOW_TITLE);
    // SAFETY: title is NUL-terminated; result is only used as an opaque handle.
    let hwnd = unsafe { FindWindowW(None, PCWSTR(title.as_ptr())) }.ok()?;
    if hwnd.0.is_null() {
        None
    } else {
        Some(hwnd)
    }
}

fn monitor_work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: cbSize is initialized and `info` is writable.
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcWork)
}

/// Returns `Some((x, y))` when the saved top-left corner still leaves a usable
/// part of the window on a connected display; mirrors 2.0.1's `savedBounds()`
/// rule (at least 50 px horizontally and the title area vertically visible).
pub fn validate_position(x: i32, y: i32, width: i32, height: i32) -> Option<(i32, i32)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let rect = RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    };
    // SAFETY: rect is a valid RECT; returns NULL when no display intersects it.
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) };
    let work = monitor_work_area(monitor)?;
    if x + width < work.left + 50
        || x > work.right - 50
        || y < work.top - 10
        || y > work.bottom - 50
    {
        None
    } else {
        Some((x, y))
    }
}
