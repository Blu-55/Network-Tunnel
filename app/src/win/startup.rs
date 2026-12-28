//! "Start with Windows": a value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` pointing at this
//! executable with `--tray` (per-user, no administrator rights, no .lnk COM
//! needed). A legacy `Startup\Network Tunnel.lnk` written by 2.0.1 is detected
//! so the setting survives migration and is replaced by the Run value.

use super::wide;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "NetworkTunnel";

fn open_key(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let path = wide(RUN_KEY);
    let mut key = HKEY::default();
    // SAFETY: NUL-terminated path, valid out-pointer; key closed by caller.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            0,
            access,
            &mut key,
        )
    };
    if rc == ERROR_SUCCESS {
        Some(key)
    } else {
        None
    }
}

fn close(key: HKEY) {
    // SAFETY: key came from a successful RegOpenKeyExW call.
    unsafe {
        let _ = RegCloseKey(key);
    }
}

fn query_value(key: HKEY) -> Option<String> {
    let name = wide(VALUE_NAME);
    let mut ty = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // SAFETY: open key, NUL-terminated value name, size query with null data.
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || size == 0 || size > 32 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: buffer sized from the query above.
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let (words, _) = buf[..size as usize].as_chunks::<2>();
    let units: Vec<u16> = words.iter().copied().map(u16::from_le_bytes).collect();
    Some(super::from_wide(&units))
}

fn legacy_shortcut() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    let path = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup")
        .join("Network Tunnel.lnk");
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

/// True when the Run value exists or the 2.0.1 Startup shortcut is present.
pub fn enabled() -> bool {
    if let Some(key) = open_key(KEY_READ) {
        let has = query_value(key).is_some();
        close(key);
        if has {
            return true;
        }
    }
    legacy_shortcut().is_some()
}

/// Creates or removes the Run value (and cleans up the legacy shortcut).
pub fn set(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let command = format!("\"{}\" --tray", exe.display());
        let key = open_key(KEY_READ | KEY_WRITE)
            .ok_or_else(|| "cannot open HKCU\\...\\Run registry key".to_string())?;
        let name = wide(VALUE_NAME);
        let value = wide(&command);
        // SAFETY: reinterpret the NUL-terminated UTF-16 buffer as bytes for the call.
        let bytes =
            unsafe { std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2) };
        // SAFETY: open key with write access, NUL-terminated value name.
        let rc = unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes)) };
        close(key);
        if rc != ERROR_SUCCESS {
            return Err(format!(
                "cannot write startup entry: Windows error {}",
                rc.0
            ));
        }
        // The Run value replaces any shortcut from 2.0.1.
        if let Some(lnk) = legacy_shortcut() {
            let _ = std::fs::remove_file(lnk);
        }
        Ok(())
    } else {
        if let Some(key) = open_key(KEY_READ | KEY_WRITE) {
            let name = wide(VALUE_NAME);
            // SAFETY: open key with write access, NUL-terminated value name.
            let rc = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
            close(key);
            if rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND {
                return Err(format!(
                    "cannot remove startup entry: Windows error {}",
                    rc.0
                ));
            }
        }
        if let Some(lnk) = legacy_shortcut() {
            let _ = std::fs::remove_file(lnk);
        }
        Ok(())
    }
}
