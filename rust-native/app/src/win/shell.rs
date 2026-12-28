//! Shell helpers: UAC elevation of our own executable, opening a URL, and
//! launching Store (MSIX/UWP) apps through `IApplicationActivationManager`.

use super::wide;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, ShellExecuteExW, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWNOACTIVATE, SW_SHOWNORMAL};

/// Starts an elevated copy of `exe` with `args` (`ShellExecuteExW` verb
/// "runas"). Returns `Err` when the user cancels UAC or the launch fails.
pub fn elevate(exe: &str, args: &str) -> Result<(), String> {
    let verb = wide("runas");
    let file = wide(exe);
    let params = wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNOACTIVATE.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialized with valid NUL-terminated strings
    // that outlive the call. A process handle may be returned; it is closed.
    let result = unsafe { ShellExecuteExW(&mut info) };
    if let Err(e) = result {
        return Err(e.to_string());
    }
    if !info.hProcess.is_invalid() {
        // SAFETY: handle was returned by ShellExecuteExW and is owned here.
        unsafe {
            let _ = CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

/// Opens an https URL in the user's default browser.
pub fn open_url(url: &str) {
    let verb = wide("open");
    let target = wide(url);
    // SAFETY: both strings are NUL-terminated and live for the call; the
    // return value is only a legacy HINSTANCE > 32 indicator and is ignored.
    unsafe {
        let _ = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Activates a packaged app by AUMID with `arguments`.
pub fn activate_aumid(aumid: &str, arguments: &str) -> Result<u32, String> {
    let aumid_w = wide(aumid);
    let args_w = wide(arguments);
    // SAFETY: CoInitializeEx on the calling thread is balanced by
    // CoUninitialize below. RPC_E_CHANGED_MODE (already initialized with a
    // different model) is fine for COM activation and reported as Ok.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
                .map_err(|e| format!("activation manager unavailable: {e}"))?;
        let result = manager
            .ActivateApplication(
                PCWSTR(aumid_w.as_ptr()),
                PCWSTR(args_w.as_ptr()),
                windows::Win32::UI::Shell::ACTIVATEOPTIONS(0),
            )
            .map_err(|e| format!("ActivateApplication failed: {e}"));
        if hr.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Keeps `PWSTR` referenced so the import list stays stable across windows-crate updates.
#[allow(dead_code)]
fn _unused(_: PWSTR) {}
