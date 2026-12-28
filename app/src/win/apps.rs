//! Application discovery: visible running apps, file descriptions, Chromium /
//! Electron detection and AUMID lookup for Store (MSIX) apps.

use super::{from_wide, wide};
use crate::platform::{canonical_path, RunningApp};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, HWND, LPARAM};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::{
    GetPackageApplicationIds, GetPackagesByPackageFamily, OpenPackageInfoByFullName,
    PackageFamilyNameFromFullName, _PACKAGE_INFO_REFERENCE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};

const SKIP_PROCESSES: &[&str] = &[
    "explorer.exe",
    "applicationframehost.exe",
    "textinputhost.exe",
    "systemsettings.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "lockapp.exe",
    "powershell.exe",
    "pwsh.exe",
    "windowsterminal.exe",
    "conhost.exe",
    "dwm.exe",
    "taskmgr.exe",
    "networktunnel.exe",
    "electron.exe",
];

/// Visible top-level windows with a non-empty title, as (pid, title).
fn visible_window_pids() -> Vec<u32> {
    unsafe extern "system" fn callback(
        hwnd: HWND,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::BOOL {
        // SAFETY: `lparam` is the &mut Vec<u32> passed by visible_window_pids.
        let pids = unsafe { &mut *(lparam.0 as *mut Vec<u32>) };
        // SAFETY: hwnd is supplied by EnumWindows and only queried.
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let mut title = [0u16; 256];
                let len = GetWindowTextW(hwnd, &mut title);
                if len > 0 {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid != 0 && !pids.contains(&pid) {
                        pids.push(pid);
                    }
                }
            }
        }
        windows::Win32::Foundation::BOOL(1)
    }
    let mut pids: Vec<u32> = Vec::new();
    // SAFETY: callback only uses the pointer to `pids`, which lives for the call.
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(&mut pids as *mut Vec<u32> as isize));
    }
    pids
}

/// Mirrors `Get-RunningApps` in 2.0.1: one entry per executable path among
/// processes that own a visible titled window, excluding system shells and
/// Network Tunnel itself.
pub fn running_apps() -> Vec<RunningApp> {
    let self_pid = unsafe {
        // SAFETY: no arguments, always succeeds.
        GetCurrentProcessId()
    };
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<RunningApp> = Vec::new();
    for pid in visible_window_pids() {
        if pid == self_pid {
            continue;
        }
        let Some(path) = super::process::full_image_path(pid) else {
            continue;
        };
        let name = Path::new(&path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() || SKIP_PROCESSES.iter().any(|s| name.eq_ignore_ascii_case(s)) {
            continue;
        }
        let key = canonical_path(&path);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let desc = file_description(&path)
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| {
                Path::new(&path)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| name.clone())
            });
        let label = format!("{desc}  ({name})");
        out.push(RunningApp { path, label, name });
    }
    out.sort_by_cached_key(|a| a.label.to_lowercase());
    out
}

/// `FileDescription` from the executable's version resource.
pub fn file_description(path: &str) -> Option<String> {
    let path_w = wide(path);
    let mut handle = 0u32;
    // SAFETY: path is NUL-terminated; handle is a valid out pointer.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path_w.as_ptr()), Some(&mut handle)) };
    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: buffer is `size` bytes as reported; the API fills at most that.
    unsafe {
        GetFileVersionInfoW(
            PCWSTR(path_w.as_ptr()),
            0,
            size,
            buf.as_mut_ptr() as *mut c_void,
        )
        .ok()?;
    }
    let translation = wide("\\VarFileInfo\\Translation");
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: buf holds the version block; sub-block string is NUL-terminated;
    // ptr/len are valid out parameters.
    unsafe {
        if !VerQueryValueW(
            buf.as_ptr() as *const c_void,
            PCWSTR(translation.as_ptr()),
            &mut ptr,
            &mut len,
        )
        .as_bool()
            || len < 4
            || ptr.is_null()
        {
            return None;
        }
    }
    // SAFETY: translation table has at least one 4-byte language/codepage pair.
    let (lang, codepage) = unsafe {
        let p = ptr as *const u16;
        (*p, *p.add(1))
    };
    let query = wide(&format!(
        "\\StringFileInfo\\{lang:04x}{codepage:04x}\\FileDescription"
    ));
    let mut sptr: *mut c_void = std::ptr::null_mut();
    let mut slen = 0u32;
    // SAFETY: same version block, valid NUL-terminated sub-block name.
    unsafe {
        if !VerQueryValueW(
            buf.as_ptr() as *const c_void,
            PCWSTR(query.as_ptr()),
            &mut sptr,
            &mut slen,
        )
        .as_bool()
            || sptr.is_null()
            || slen == 0
        {
            return None;
        }
    }
    // SAFETY: sptr points to `slen` UTF-16 code units inside `buf`.
    let units = unsafe { std::slice::from_raw_parts(sptr as *const u16, slen as usize) };
    let text = from_wide(units).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn chromium_marker(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".pak")
        || matches!(
            lower.as_str(),
            "icudtl.dat" | "chrome_elf.dll" | "msedge_elf.dll" | "libcef.dll"
        )
        || lower.starts_with("v8_context_snapshot")
}

fn dir_has_marker(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if chromium_marker(name) {
                    return true;
                }
            }
        }
    }
    false
}

/// Mirrors `Test-ChromiumApp`: looks for Chromium/Electron runtime files next
/// to the executable or in a direct subfolder (e.g. `Application\`, `app\`).
pub fn is_chromium_app(path: &str) -> bool {
    let p = Path::new(path);
    let Some(dir) = p.parent() else {
        return false;
    };
    if dir_has_marker(dir) {
        return true;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let sub = entry.path();
            if sub.is_dir() && dir_has_marker(&sub) {
                return true;
            }
        }
    }
    false
}

/// Resolves the Application User Model ID for an executable installed under
/// `...\WindowsApps\...`. Uses the package folder name to find the package
/// family, then lists the package's application IDs (the first one is used if
/// the executable cannot be matched, matching 2.0.1's `Get-PackagedAumid`).
pub fn packaged_aumid(exe_path: &str) -> Option<String> {
    let lower = exe_path.to_ascii_lowercase();
    let marker = "\\windowsapps\\";
    let idx = lower.find(marker)?;
    let rest = &exe_path[idx + marker.len()..];
    let folder = rest.split('\\').next()?;
    if folder.is_empty() {
        return None;
    }
    let folder_w = wide(folder);
    let mut family_len = 0u32;
    // SAFETY: first call with zero length asks only for the required length.
    let rc = unsafe {
        PackageFamilyNameFromFullName(PCWSTR(folder_w.as_ptr()), &mut family_len, PWSTR::null())
    };
    if family_len == 0 {
        return None;
    }
    let _ = rc;
    let mut family = vec![0u16; family_len as usize + 1];
    // SAFETY: buffer holds `family_len` UTF-16 units as reported.
    let rc = unsafe {
        PackageFamilyNameFromFullName(
            PCWSTR(folder_w.as_ptr()),
            &mut family_len,
            PWSTR(family.as_mut_ptr()),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    family.truncate(family_len as usize);

    // Enumerate full package names for this family (user's installed packages).
    let mut count = 0u32;
    let mut buf_len = 0u32;
    // SAFETY: null arrays/buffers with zero lengths is the documented size query.
    let rc = unsafe {
        GetPackagesByPackageFamily(
            PCWSTR(family.as_ptr()),
            &mut count,
            None,
            &mut buf_len,
            PWSTR::null(),
        )
    };
    if count == 0 || buf_len == 0 {
        let _ = rc;
        return None;
    }
    let mut full_names: Vec<PWSTR> = vec![PWSTR::null(); count as usize];
    let mut name_buf = vec![0u16; buf_len as usize + 1];
    // SAFETY: arrays are sized from the first (size-query) call.
    let rc = unsafe {
        GetPackagesByPackageFamily(
            PCWSTR(family.as_ptr()),
            &mut count,
            Some(full_names.as_mut_ptr()),
            &mut buf_len,
            PWSTR(name_buf.as_mut_ptr()),
        )
    };
    if rc != ERROR_SUCCESS || count == 0 || full_names[0].is_null() {
        return None;
    }
    let first_full = PCWSTR(full_names[0].0);

    let mut info_ref: *mut _PACKAGE_INFO_REFERENCE = std::ptr::null_mut();
    // SAFETY: valid full package name, valid out pointer.
    let rc = unsafe { OpenPackageInfoByFullName(first_full, 0, &mut info_ref) };
    if rc != ERROR_SUCCESS || info_ref.is_null() {
        return None;
    }

    let mut bytes = 0u32;
    let mut app_count = 0u32;
    // SAFETY: first call with null buffer queries the required byte size.
    let _ = unsafe { GetPackageApplicationIds(info_ref, &mut bytes, None, Some(&mut app_count)) };
    let mut aumid: Option<String> = None;
    if bytes > 0 && app_count > 0 {
        let mut data = vec![0u8; bytes as usize];
        let mut returned_count = 0u32;
        // SAFETY: buffer is `bytes` long as reported; the API writes pointers
        // into that same buffer plus the count.
        let rc = unsafe {
            GetPackageApplicationIds(
                info_ref,
                &mut bytes,
                Some(data.as_mut_ptr()),
                Some(&mut returned_count),
            )
        };
        if rc == ERROR_SUCCESS && returned_count > 0 {
            // SAFETY: the first entry is a PWSTR pointing into `data`.
            let first_ptr = unsafe { *(data.as_ptr() as *const *const u16) };
            if !first_ptr.is_null() {
                let base = data.as_ptr() as usize;
                let addr = first_ptr as usize;
                if addr >= base && addr < base + data.len() {
                    // SAFETY: NUL-terminated UTF-16 string inside the buffer.
                    let mut n = 0usize;
                    unsafe {
                        while addr + n * 2 + 2 <= base + data.len() {
                            if *(first_ptr.add(n)) == 0 {
                                break;
                            }
                            n += 1;
                        }
                        let units = std::slice::from_raw_parts(first_ptr, n);
                        let s = String::from_utf16_lossy(units);
                        if !s.is_empty() {
                            aumid = Some(s);
                        }
                    }
                }
            }
        }
    }
    // SAFETY: info_ref came from OpenPackageInfoByFullName.
    unsafe {
        let _ = windows::Win32::Storage::Packaging::Appx::ClosePackageInfo(info_ref);
    }
    aumid
}

/// Helper so the engine can keep the same message regardless of the exact
/// `HANDLE` type version in use.
#[allow(dead_code)]
fn _unused(_: HANDLE, _: usize) {
    let _ = size_of::<usize>();
}
