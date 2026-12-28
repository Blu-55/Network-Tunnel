//! WinINet / Internet Settings registry access for the "Whole PC" proxy.
//!
//! Only `ProxyEnable` and `ProxyServer` under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` are
//! touched (the same two values Network Tunnel 2.0.1 changed). Both are
//! snapshotted with their exact registry type and bytes, and restoring writes
//! the original type/data back (deleting a value that did not exist before).
//! After any change `InternetSetOptionW(INTERNET_OPTION_SETTINGS_CHANGED /
//! REFRESH)` tells WinINet and browsers to reload the configuration.

use super::wide;
use crate::platform::{ProxyState, RegValue};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Networking::WinInet::{
    InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_VALUE_TYPE,
};

const INTERNET_SETTINGS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
const VALUE_ENABLE: &str = "ProxyEnable";
const VALUE_SERVER: &str = "ProxyServer";
const MAX_VALUE_BYTES: u32 = 64 * 1024;

fn open_key(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let path = wide(INTERNET_SETTINGS);
    let mut key = HKEY::default();
    // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the call;
    // `key` is a valid out-pointer. On success the returned HKEY is closed by
    // the caller through `close_key`.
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

fn close_key(key: HKEY) {
    // SAFETY: `key` was returned by a successful `RegOpenKeyExW` and is not
    // used afterwards.
    unsafe {
        let _ = RegCloseKey(key);
    }
}

fn query_raw(key: HKEY, name: &str) -> Option<RegValue> {
    let name_w = wide(name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // SAFETY: `key` is an open key; `name_w` is NUL-terminated; a null data
    // pointer asks only for type and size.
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || size > MAX_VALUE_BYTES {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: `buf` is writable for `size` bytes as just reported; the API
    // writes at most `size` bytes and updates `size` to the copied length.
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            if size == 0 {
                None
            } else {
                Some(buf.as_mut_ptr())
            },
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || size > MAX_VALUE_BYTES {
        return None;
    }
    buf.truncate(size as usize);
    Some(RegValue {
        ty: ty.0,
        data: buf,
    })
}

fn delete_value(key: HKEY, name: &str) -> Result<(), String> {
    let name_w = wide(name);
    // SAFETY: key is open with KEY_SET_VALUE; `name_w` is NUL-terminated.
    let rc = unsafe { RegDeleteValueW(key, PCWSTR(name_w.as_ptr())) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("cannot delete {name}: Windows error {}", rc.0))
    }
}

fn write_value(key: HKEY, name: &str, value: Option<&RegValue>) -> Result<(), String> {
    let Some(value) = value else {
        return delete_value(key, name);
    };
    let name_w = wide(name);
    // SAFETY: key is open with KEY_WRITE; `name_w` is NUL-terminated; the data
    // slice outlives the call and has exactly `value.data.len()` bytes.
    let rc = unsafe {
        RegSetValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            0,
            REG_VALUE_TYPE(value.ty),
            Some(&value.data),
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("cannot write {name}: Windows error {}", rc.0))
    }
}

/// Reads the current WinINet proxy values, preserving existence, type and bytes.
pub fn read() -> ProxyState {
    let Some(key) = open_key(KEY_READ) else {
        return ProxyState::default();
    };
    let state = ProxyState {
        enable: query_raw(key, VALUE_ENABLE),
        server: query_raw(key, VALUE_SERVER),
    };
    close_key(key);
    state
}

/// Writes the exact state (value/absence and type per value) and notifies
/// WinINet. Every registry write and the refresh calls are checked; the first
/// failure is reported after all cleanup attempts were made.
pub fn write(state: &ProxyState) -> Result<(), String> {
    let key = open_key(KEY_READ | KEY_WRITE)
        .ok_or_else(|| "cannot open Internet Settings registry key".to_string())?;
    let mut result = Ok(());
    if let Err(e) = write_value(key, VALUE_ENABLE, state.enable.as_ref()) {
        result = Err(e);
    }
    if let Err(e) = write_value(key, VALUE_SERVER, state.server.as_ref()) {
        if result.is_ok() {
            result = Err(e);
        }
    }
    close_key(key);
    let refreshed = refresh();
    match (result, refreshed) {
        (Err(e), _) => Err(e),
        (Ok(()), Err(e)) => Err(e),
        (Ok(()), Ok(())) => Ok(()),
    }
}

/// Tells WinINet/browsers that per-connection and settings caches must be
/// reloaded. Mirrors `Refresh-Proxy` in 2.0.1 (options 39 then 37).
pub fn refresh() -> Result<(), String> {
    // SAFETY: both calls pass no buffer, only the documented option codes with
    // a null handle meaning "current user settings".
    unsafe {
        InternetSetOptionW(None, INTERNET_OPTION_SETTINGS_CHANGED, None, 0)
            .map_err(|e| format!("InternetSetOptionW(SETTINGS_CHANGED) failed: {e}"))?;
        InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0)
            .map_err(|e| format!("InternetSetOptionW(REFRESH) failed: {e}"))?;
    }
    Ok(())
}
