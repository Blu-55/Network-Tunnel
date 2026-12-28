//! System tray icon on a dedicated thread: a hidden top-level window receives
//! the `Shell_NotifyIconW` callback, shows a native popup menu (Turn On/Off,
//! Open app, Exit), re-adds the icon after Explorer restarts and toggles
//! between the gray (off) and green (on) icons.

use super::{icon, wide};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, LoadCursorW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
    SetWindowLongPtrW, TrackPopupMenuEx, TranslateMessage, UnregisterClassW, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, MF_SEPARATOR, MF_STRING, MSG, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

/// Actions the tray forwards to the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Toggle,
    Open,
    Exit,
}

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_TRAY_UPDATE: u32 = WM_APP + 2;
const WM_TRAY_EXIT: u32 = WM_APP + 3;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1; // NINF_KEY from shellapi.h
const CMD_TOGGLE: usize = 1;
const CMD_OPEN: usize = 2;
const CMD_EXIT: usize = 3;
const TRAY_ICON_ID: u32 = 1;
const CLASS_NAME: &str = "NetworkTunnelTrayHost";

/// Tooltip shared between the UI thread (set_state) and the tray thread.
struct Shared {
    tooltip: Mutex<String>,
}

struct TrayCtx {
    hwnd: HWND,
    on: bool,
    icon_on: windows::Win32::UI::WindowsAndMessaging::HICON,
    icon_off: windows::Win32::UI::WindowsAndMessaging::HICON,
    shared: Arc<Shared>,
    actions: Sender<TrayAction>,
    wake: Box<dyn Fn() + Send>,
    taskbar_created: u32,
}

impl TrayCtx {
    fn send(&self, action: TrayAction) {
        if self.actions.send(action).is_ok() {
            (self.wake)();
        }
    }
}

fn fill_tip(dst: &mut [u16; 128], text: &str) {
    let units: Vec<u16> = text.encode_utf16().take(127).collect();
    dst[..units.len()].copy_from_slice(&units);
    dst[units.len()] = 0;
}

fn icon_data(ctx: &TrayCtx, with_tip: bool) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: ctx.hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_SHOWTIP,
        uCallbackMessage: WM_TRAY_CALLBACK,
        hIcon: if ctx.on { ctx.icon_on } else { ctx.icon_off },
        ..Default::default()
    };
    if with_tip {
        data.uFlags |= NIF_TIP;
        let tip = ctx
            .shared
            .tooltip
            .lock()
            .map(|t| t.clone())
            .unwrap_or_else(|_| "Network Tunnel".to_string());
        fill_tip(&mut data.szTip, &tip);
    }
    data
}

fn add_icon(ctx: &TrayCtx) {
    let data = icon_data(ctx, true);
    // SAFETY: `ctx.hwnd` is our live window and `data` is a fully initialized
    // NOTIFYICONDATAW for the lifetime of the call.
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            let version = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: ctx.hwnd,
                uID: TRAY_ICON_ID,
                Anonymous: NOTIFYICONDATAW_0 {
                    uVersion: NOTIFYICON_VERSION_4,
                },
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &version);
        }
    }
}

fn modify_icon(ctx: &TrayCtx) {
    let data = icon_data(ctx, true);
    // SAFETY: same invariants as `add_icon`; NIM_MODIFY on a missing icon is a
    // harmless false return.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

fn remove_icon(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    // SAFETY: deleting the icon for our own hidden window is always safe.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

fn show_menu(ctx: &mut TrayCtx) {
    // SAFETY: menu APIs are called on the tray thread with owned menu handle;
    // strings passed as literals are NUL-terminated UTF-16 (`w!`).
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let toggle = if ctx.on {
            w!("Turn OFF")
        } else {
            w!("Turn ON")
        };
        let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE, toggle);
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN, w!("Open app"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("Exit"));
        let _ = SetForegroundWindow(ctx.hwnd);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_RIGHTBUTTON | TPM_RETURNCMD).0,
            pt.x,
            pt.y,
            ctx.hwnd,
            None,
        )
        .0 as usize;
        let _ = PostMessageW(ctx.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match cmd {
            CMD_TOGGLE => {
                ctx.send(TrayAction::Toggle);
            }
            CMD_OPEN => {
                ctx.send(TrayAction::Open);
            }
            CMD_EXIT => {
                ctx.send(TrayAction::Exit);
            }
            _ => {}
        }
    }
}

fn ctx_from(hwnd: HWND) -> Option<&'static mut TrayCtx> {
    // SAFETY: GWLP_USERDATA was set to the Box pointer right after creation and
    // cleared before the Box is dropped on the same thread.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TrayCtx;
    if ptr.is_null() {
        None
    } else {
        // SAFETY: pointer is the live Box owned by this window's thread.
        Some(unsafe { &mut *ptr })
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TRAY_CALLBACK {
        if let Some(ctx) = ctx_from(hwnd) {
            let event = (lparam.0 as u32) & 0xFFFF;
            if matches!(event, NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP) {
                ctx.send(TrayAction::Open);
            } else if event == WM_CONTEXTMENU || event == WM_RBUTTONUP {
                show_menu(ctx);
            }
        }
        return LRESULT(0);
    }
    if msg == WM_TRAY_UPDATE {
        if let Some(ctx) = ctx_from(hwnd) {
            let on = wparam.0 != 0;
            ctx.on = on;
            modify_icon(ctx);
        }
        return LRESULT(0);
    }
    if msg == WM_TRAY_EXIT {
        remove_icon(hwnd);
        // SAFETY: DestroyWindow on our own live window; WM_DESTROY posts quit.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return LRESULT(0);
    }
    if msg == WM_CLOSE {
        remove_icon(hwnd);
        // SAFETY: same as above.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        // SAFETY: ends the tray thread's message loop.
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    // Re-add the icon when Explorer (re)starts and broadcasts TaskbarCreated.
    let taskbar_msg = ctx_from(hwnd).map(|c| c.taskbar_created).unwrap_or(0);
    if msg != 0 && msg == taskbar_msg {
        if let Some(ctx) = ctx_from(hwnd) {
            add_icon(ctx);
        }
        return LRESULT(0);
    }
    // SAFETY: default processing for all unhandled messages.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn tray_thread(
    actions: Sender<TrayAction>,
    ready: Sender<Option<TrayHandle>>,
    wake: Box<dyn Fn() + Send>,
) {
    let (icon_on, icon_off) = {
        let make = |on: bool| {
            let rgba = icon::logo_rgba(32, on);
            icon::create_hicon(&rgba, 32)
        };
        (make(true), make(false))
    };
    let (Some(icon_on), Some(icon_off)) = (icon_on, icon_off) else {
        let _ = ready.send(None);
        return;
    };
    let class = wide(CLASS_NAME);
    let title = wide("Network Tunnel Tray");
    // SAFETY: GetModuleHandleW(None) returns the main module handle.
    let hmodule = unsafe { GetModuleHandleW(None) }.ok();
    let hinstance = HINSTANCE(hmodule.map(|h| h.0).unwrap_or(std::ptr::null_mut()));
    let class_name = PCWSTR(class.as_ptr());
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        // SAFETY: shared system arrow cursor; LoadCursorW returns a shared handle.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        lpszClassName: class_name,
        ..Default::default()
    };
    // SAFETY: `wc` is a valid WNDCLASSEXW with cbSize set; registration result
    // being zero only means the class already exists in this process.
    unsafe {
        let _ = RegisterClassExW(&wc);
    }
    // SAFETY: all pointers reference live NUL-terminated buffers or owned
    // handles; the window is created hidden (WS_OVERLAPPED, no WS_VISIBLE).
    let created = unsafe {
        CreateWindowExW(
            Default::default(),
            class_name,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
    };
    let Ok(hwnd) = created else {
        icon::destroy_hicon(icon_on);
        icon::destroy_hicon(icon_off);
        let _ = ready.send(None);
        return;
    };
    // SAFETY: RegisterWindowMessageW only registers a broadcast message id.
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let shared = Arc::new(Shared {
        tooltip: Mutex::new("Network Tunnel - OFF".to_string()),
    });
    let ctx = Box::new(TrayCtx {
        hwnd,
        on: false,
        icon_on,
        icon_off,
        shared: shared.clone(),
        actions,
        wake,
        taskbar_created,
    });
    let raw = Box::into_raw(ctx);
    // SAFETY: store the owned pointer in our own window's user-data slot.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
    }
    {
        // SAFETY: raw is valid until after the message loop below.
        let ctx_ref = unsafe { &*raw };
        add_icon(ctx_ref);
    }
    let _ = ready.send(Some(TrayHandle {
        hwnd: hwnd.0 as isize,
        shared,
    }));

    let mut msg = MSG::default();
    // SAFETY: standard GetMessage loop for this thread's windows.
    unsafe {
        loop {
            let ret = GetMessageW(&mut msg, HWND::default(), 0, 0);
            if ret.0 <= 0 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Clear the slot before reclaiming the Box.
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = UnregisterClassW(class_name, hinstance);
    }
    // SAFETY: the message loop ended, so no further wnd_proc can observe the ctx.
    let ctx = unsafe { Box::from_raw(raw) };
    icon::destroy_hicon(ctx.icon_on);
    icon::destroy_hicon(ctx.icon_off);
}

/// Handle to the tray thread; cloning is not needed, messages are posted to
/// the tray window from any thread.
pub struct TrayHandle {
    hwnd: isize,
    shared: Arc<Shared>,
}

impl TrayHandle {
    /// Starts the tray thread. Returns `None` if the icon or window could not
    /// be created (the app then continues without a tray icon).
    pub fn start(
        actions: Sender<TrayAction>,
        wake: impl Fn() + Send + 'static,
    ) -> Option<TrayHandle> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || tray_thread(actions, tx, Box::new(wake)))
            .ok()?;
        rx.recv_timeout(Duration::from_secs(3)).ok().flatten()
    }

    /// Updates the icon (green/gray) and tooltip. Cheap; called from the UI
    /// thread whenever the engine state changes.
    pub fn set_state(&self, on: bool, tooltip: &str) {
        if let Ok(mut t) = self.shared.tooltip.lock() {
            *t = tooltip.to_string();
        }
        let hwnd = HWND(self.hwnd as *mut c_void);
        // SAFETY: hwnd is our tray window for as long as the handle exists;
        // the message only carries the on flag and takes the tooltip from Shared.
        unsafe {
            let _ = PostMessageW(hwnd, WM_TRAY_UPDATE, WPARAM(on as usize), LPARAM(0));
        }
    }

    /// Removes the icon and stops the tray thread (asynchronous).
    pub fn exit(&self) {
        let hwnd = HWND(self.hwnd as *mut c_void);
        // SAFETY: posts to our tray window; safe if the window already closed.
        unsafe {
            let _ = PostMessageW(hwnd, WM_TRAY_EXIT, WPARAM(0), LPARAM(0));
        }
    }
}
