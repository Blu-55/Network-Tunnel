//! Receive new-window notifications without injecting into other applications.

use super::process;
use crate::platform::{self, ProcessInfo};
use std::cell::RefCell;
use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetAncestor, GetMessageW, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, PeekMessageW, PostThreadMessageW, EVENT_OBJECT_SHOW, GA_ROOT, MSG,
    OBJID_WINDOW, PM_NOREMOVE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT,
};

struct Listener {
    paths: Vec<(String, String)>,
    on_window: Box<dyn Fn(ProcessInfo) + Send>,
}

thread_local! {
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

pub(super) struct AppWatch {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl AppWatch {
    pub(super) fn start(
        paths: Vec<String>,
        on_window: Box<dyn Fn(ProcessInfo) + Send>,
    ) -> Option<Self> {
        let paths = paths
            .into_iter()
            .filter_map(|path| {
                let name = Path::new(&path).file_name()?.to_str()?.to_string();
                Some((name, path))
            })
            .collect();
        let (ready, started) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("app-window-watch".into())
            .spawn(move || listen(Listener { paths, on_window }, ready))
            .ok()?;
        Some(Self {
            thread_id: started.recv().ok()?,
            thread: Some(thread),
        })
    }
}

impl Drop for AppWatch {
    fn drop(&mut self) {
        // SAFETY: the receiver creates its native message queue before sending its ID.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn listen(listener: Listener, ready: mpsc::Sender<u32>) {
    LISTENER.with(|slot| slot.replace(Some(listener)));
    let mut message = MSG::default();
    // SAFETY: `message` is writable; PeekMessage initializes this thread's queue.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    // SAFETY: the out-of-context callback lives in this executable and runs
    // on this thread inside the message loop below.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_SHOW,
            None,
            Some(on_window_event),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    if hook.is_invalid() {
        return;
    }
    // SAFETY: both GetMessage and UnhookWinEvent run on the registering thread.
    unsafe {
        if ready.send(GetCurrentThreadId()).is_ok() {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
        let _ = UnhookWinEvent(hook);
    }
}

unsafe extern "system" fn on_window_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_invalid() || object != OBJID_WINDOW.0 || child != 0 {
        return;
    }
    // SAFETY: hwnd came from Windows. Both queries tolerate a destroyed window.
    let mut pid = 0;
    let mut rect = RECT::default();
    unsafe {
        // Chromium creates hidden bookkeeping windows before its browser
        // window. Closing those can leave the real window free to appear later.
        if GetAncestor(hwnd, GA_ROOT) != hwnd
            || !IsWindowVisible(hwnd).as_bool()
            || GetWindowRect(hwnd, &mut rect).is_err()
            || rect.right - rect.left < 32
            || rect.bottom - rect.top < 32
        {
            return;
        }
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return;
    }
    LISTENER.with_borrow(|listener| {
        if let Some(listener) = listener {
            let info = process::process_info_if(pid, |exe| {
                let Some(name) = Path::new(exe).file_name().and_then(|name| name.to_str()) else {
                    return false;
                };
                listener.paths.iter().any(|(selected_name, path)| {
                    selected_name.eq_ignore_ascii_case(name) && platform::same_path(exe, path)
                })
            });
            if let Some(info) = info {
                (listener.on_window)(info);
            }
        }
    });
}
