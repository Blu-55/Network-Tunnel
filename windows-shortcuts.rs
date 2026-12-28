//! Windows Shell Link access shared by the app and installer.

use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::core::{Interface, BSTR, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IPropertyStore, PSCoerceToCanonicalValue, PROPERTYKEY,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT, SLGP_RAWPATH,
};

pub const DESKTOP_APP_ID: &str = "NetworkTunnel.Desktop";
pub const LEGACY_SHORTCUT_LAUNCHER: &str = "NetworkTunnelShortcut.exe";

pub fn shortcut_host() -> Option<PathBuf> {
    std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join("wscript.exe"))
}

pub fn shortcut_script(settings: &Path) -> PathBuf {
    settings.join("shortcut-launch.js")
}

pub fn shortcut_prefix(exe: &Path, settings: &Path) -> String {
    format!(
        "//nologo \"{}\" \"{}\" ",
        shortcut_script(settings).display(),
        exe.display()
    )
}

pub fn tunneled_args<'a>(
    target: &Path,
    args: &'a str,
    exe: &Path,
    settings: &Path,
) -> Option<&'a str> {
    let args = if shortcut_host().is_some_and(|host| same_target(target, &host)) {
        args.strip_prefix(&shortcut_prefix(exe, settings))?
    } else if same_target(target, exe)
        || same_target(target, &exe.with_file_name(LEGACY_SHORTCUT_LAUNCHER))
    {
        args
    } else {
        return None;
    };
    args.starts_with("--launch ").then_some(args)
}

fn path_wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub fn with_link<T>(
    operation: impl FnOnce(IShellLinkW) -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    // SAFETY: all interfaces are scoped to the operation and each successful
    // initialization is balanced on the same thread.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if init.is_err() && init != RPC_E_CHANGED_MODE {
            return Err(init.into());
        }
        let result = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).and_then(operation);
        if init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

pub fn create(
    lnk: &Path,
    target: &Path,
    args: &str,
    icon: &Path,
    description: &str,
    app_id: &str,
) -> Result<(), String> {
    if let Some(parent) = lnk.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    let name = path_wide(lnk);
    let target_path = path_wide(target);
    let workdir = path_wide(target.parent().unwrap_or(Path::new("")));
    let icon = path_wide(icon);
    let args: Vec<_> = args.encode_utf16().chain(Some(0)).collect();
    let description: Vec<_> = description.encode_utf16().chain(Some(0)).collect();
    // SAFETY: all strings are NUL-terminated and outlive their calls.
    with_link(|link| unsafe {
        link.SetPath(PCWSTR(target_path.as_ptr()))?;
        link.SetArguments(PCWSTR(args.as_ptr()))?;
        link.SetWorkingDirectory(PCWSTR(workdir.as_ptr()))?;
        link.SetIconLocation(PCWSTR(icon.as_ptr()), 0)?;
        link.SetDescription(PCWSTR(description.as_ptr()))?;
        set_app_id(&link, app_id)?;
        let file: IPersistFile = link.cast()?;
        file.Save(PCWSTR(name.as_ptr()), true)
    })
    .map_err(|e| format!("Cannot save {}: {e}", lnk.display()))
}

pub fn set_app_id(link: &IShellLinkW, app_id: &str) -> windows::core::Result<bool> {
    let store: IPropertyStore = link.cast()?;
    // SAFETY: the store is live and the key and value outlive their calls.
    unsafe {
        let current = store.GetValue(&PKEY_AppUserModel_ID)?;
        if BSTR::try_from(&current).is_ok_and(|value| value == app_id) {
            return Ok(false);
        }
        set_string_property(&store, &PKEY_AppUserModel_ID, app_id)?;
        store.Commit()?;
    }
    Ok(true)
}

pub fn set_string_property(
    store: &IPropertyStore,
    key: &PROPERTYKEY,
    text: &str,
) -> windows::core::Result<()> {
    let mut value = PROPVARIANT::from(text);
    // SAFETY: key and value are valid for the duration of both COM calls.
    unsafe {
        PSCoerceToCanonicalValue(key, &mut value)?;
        store.SetValue(key, &value)
    }
}

pub fn read(lnk: &Path) -> Option<(PathBuf, String)> {
    let name = path_wide(lnk);
    let mut path = vec![0u16; 32768];
    let mut args = vec![0u16; 32768];
    // SAFETY: name is NUL-terminated and COM writes into the provided buffers.
    with_link(|link| unsafe {
        let file: IPersistFile = link.cast()?;
        file.Load(PCWSTR(name.as_ptr()), STGM_READ)?;
        link.GetPath(&mut path, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        link.GetArguments(&mut args)
    })
    .ok()?;
    let path_end = path.iter().position(|&c| c == 0)?;
    let args_end = args.iter().position(|&c| c == 0)?;
    Some((
        PathBuf::from(std::ffi::OsString::from_wide(&path[..path_end])),
        String::from_utf16(&args[..args_end]).ok()?,
    ))
}

pub fn desktop() -> Result<PathBuf, String> {
    // SAFETY: the API returns an owned, NUL-terminated string allocated by COM.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
            .map_err(|e| format!("Cannot find the Windows desktop: {e}"))?;
        let result = PathBuf::from(std::ffi::OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Ok(result)
    }
}

pub fn desktop_links<T>(
    match_link: impl Fn(&Path, &str) -> Option<T>,
) -> Result<Vec<(PathBuf, T)>, String> {
    let desktop = desktop()?;
    let scan_error = |e| format!("Cannot scan {}: {e}", desktop.display());
    let mut matches = Vec::new();
    for entry in fs::read_dir(&desktop).map_err(scan_error)? {
        let entry = entry.map_err(scan_error)?;
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            continue;
        }
        if let Some((link_target, args)) = read(&path) {
            if let Some(value) = match_link(&link_target, &args) {
                matches.push((path, value));
            }
        }
    }
    Ok(matches)
}

pub fn same_target(a: &Path, b: &Path) -> bool {
    let a = a.to_string_lossy();
    let b = b.to_string_lossy();
    a.strip_prefix(r"\\?\")
        .unwrap_or(&a)
        .eq_ignore_ascii_case(b.strip_prefix(r"\\?\").unwrap_or(&b))
}
