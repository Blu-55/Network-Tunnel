use crate::{cmdline, model::AppEntry, platform, windows_shortcuts};
use std::fs;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::core::{Interface, HRESULT, PCWSTR};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, E_FAIL};
use windows::Win32::Storage::FileSystem::MoveFileW;
use windows::Win32::System::Com::{IPersistFile, STGM_READWRITE};
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_UPDATEITEM, SHCNF_PATHW};

const TUNNELED_SHORTCUT_APP_ID: &str = "NetworkTunnel.TunneledShortcut";
const LAUNCH_SCRIPT: &[u8] = br#"
var args = WScript.Arguments;
if (args.length !== 3 || args(1) !== "--launch" || args(2).indexOf('"') !== -1) {
    WScript.Quit(1);
}
new ActiveXObject("Shell.Application").ShellExecute(
    args(0), '--launch "' + args(2) + '"', "", "open", 1
);
"#;

fn launch_path(args: &str) -> Option<String> {
    let mut args = cmdline::split_args(args).into_iter();
    match (args.next().as_deref(), args.next(), args.next()) {
        (Some("--launch"), Some(path), None) if super::single::valid_launch_path(&path) => {
            Some(path)
        }
        _ => None,
    }
}

fn links(exe: &Path, settings: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    windows_shortcuts::desktop_links(|target, args| {
        launch_path(windows_shortcuts::tunneled_args(
            target, args, exe, settings,
        )?)
    })
}

fn install_script(settings: &Path) -> Result<PathBuf, String> {
    let host = windows_shortcuts::shortcut_host()
        .filter(|host| host.is_file())
        .ok_or("Cannot find Windows Script Host.")?;
    let script = windows_shortcuts::shortcut_script(settings);
    if fs::read(&script)
        .as_deref()
        .is_ok_and(|data| data == LAUNCH_SCRIPT)
    {
        return Ok(host);
    }
    fs::create_dir_all(settings).map_err(|e| e.to_string())?;
    let mut staged = tempfile::NamedTempFile::new_in(settings).map_err(|e| e.to_string())?;
    staged.write_all(LAUNCH_SCRIPT).map_err(|e| e.to_string())?;
    staged.persist(&script).map_err(|e| e.to_string())?;
    Ok(host)
}

fn launch_arguments(prefix: &str, app: &str) -> String {
    format!("{prefix}--launch {}", cmdline::quote_arg(app))
}

pub(super) fn paths(apps: &[AppEntry]) -> Result<Vec<String>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let settings = crate::settings::settings_dir();
    let links = links(&exe, &settings)?;
    if !links.is_empty() {
        let host = install_script(&settings)?;
        let prefix = windows_shortcuts::shortcut_prefix(&exe, &settings);
        for (link, path) in &links {
            let upgrade_icon = apps.iter().any(|app| platform::same_path(&app.path, path));
            upgrade_shortcut(
                link,
                path,
                &host,
                &launch_arguments(&prefix, path),
                upgrade_icon,
            )
            .map_err(|e| format!("Cannot update {}: {e}", link.display()))?;
        }
    }
    let _ = fs::remove_file(exe.with_file_name(windows_shortcuts::LEGACY_SHORTCUT_LAUNCHER));
    Ok(links.into_iter().map(|(_, path)| path).collect())
}

fn upgrade_shortcut(
    lnk: &Path,
    app_path: &str,
    host: &Path,
    arguments: &str,
    upgrade_icon: bool,
) -> windows::core::Result<()> {
    let name: Vec<_> = lnk.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut location = vec![0; 32768];
    let mut index = 0;
    // SAFETY: name and icon paths are NUL-terminated. GetIconLocation writes
    // only into the buffers provided for the lifetime of the call.
    windows_shortcuts::with_link(|link| unsafe {
        let file: IPersistFile = link.cast()?;
        file.Load(PCWSTR(name.as_ptr()), STGM_READWRITE)?;
        let mut target = vec![0; 32768];
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        let retargeted =
            !windows_shortcuts::same_target(Path::new(&super::from_wide(&target)), host);
        if retargeted {
            let host: Vec<_> = host.as_os_str().encode_wide().chain(Some(0)).collect();
            let args = super::wide(arguments);
            link.SetPath(PCWSTR(host.as_ptr()))?;
            link.SetArguments(PCWSTR(args.as_ptr()))?;
        }
        let identity_changed = windows_shortcuts::set_app_id(&link, TUNNELED_SHORTCUT_APP_ID)?;
        link.GetIconLocation(&mut location, &mut index)?;
        // Upgrade the original unbadged icon, preserving any custom icon.
        let icon_changed = upgrade_icon
            && index == 0
            && platform::same_path(&super::from_wide(&location), app_path);
        if icon_changed {
            let icon = super::shortcut_icon::cached(app_path)
                .map_err(|error| windows::core::Error::new(E_FAIL, error.to_string()))?;
            let icon: Vec<_> = icon.as_os_str().encode_wide().chain(Some(0)).collect();
            link.SetIconLocation(PCWSTR(icon.as_ptr()), 0)?;
        }
        if retargeted || identity_changed || icon_changed {
            file.Save(PCWSTR(name.as_ptr()), true)?;
            SHChangeNotify(
                SHCNE_UPDATEITEM,
                SHCNF_PATHW,
                Some(name.as_ptr().cast()),
                None,
            );
        }
        Ok(())
    })
}

pub(super) fn create(app: &AppEntry) -> Result<(), String> {
    if !super::single::valid_launch_path(&app.path) {
        return Err("The app path is too long or invalid.".into());
    }
    let icon = Path::new(&app.path);
    if !icon.is_file() {
        return Err(format!("The app could not be found:\n{}", app.path));
    }
    let target = std::env::current_exe().map_err(|e| e.to_string())?;
    let settings = crate::settings::settings_dir();
    if links(&target, &settings)?
        .iter()
        .any(|(_, p)| platform::same_path(p, &app.path))
    {
        return Ok(());
    }
    let icon = super::shortcut_icon::cached(&app.path)
        .map_err(|error| format!("Cannot save the shortcut icon: {error}"))?;
    let host = install_script(&settings)?;
    let prefix = windows_shortcuts::shortcut_prefix(&target, &settings);
    let desktop = windows_shortcuts::desktop()?;
    let mut label = String::new();
    let mut length = 0;
    for ch in app.label.chars() {
        if ch.is_control() || r#"<>:"/\|?*"#.contains(ch) {
            continue;
        }
        length += ch.len_utf16();
        if length > 140 {
            break;
        }
        label.push(ch);
    }
    let label = label.trim_matches([' ', '.']);
    let label = if label.is_empty() { "App" } else { label };
    let staged = tempfile::tempdir_in(&desktop).map_err(|e| e.to_string())?;
    let link = staged.path().join("shortcut.lnk");
    windows_shortcuts::create(
        &link,
        &host,
        &launch_arguments(&prefix, &app.path),
        &icon,
        "Open this app through Network Tunnel",
        TUNNELED_SHORTCUT_APP_ID,
    )?;
    let source: Vec<_> = link.as_os_str().encode_wide().chain(Some(0)).collect();
    for number in 1.. {
        let name = if number == 1 {
            format!("{label} (Tunneled).lnk")
        } else {
            format!("{label} (Tunneled) ({number}).lnk")
        };
        let path = desktop.join(name);
        let dest: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: both paths are NUL-terminated. MoveFileW never replaces a file.
        match unsafe { MoveFileW(PCWSTR(source.as_ptr()), PCWSTR(dest.as_ptr())) } {
            Ok(()) => return Ok(()),
            Err(e)
                if [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS]
                    .map(|code| HRESULT::from_win32(code.0))
                    .contains(&e.code()) => {}
            Err(e) => return Err(format!("Cannot create {}: {e}", path.display())),
        }
    }
    unreachable!()
}

pub(super) fn delete(app_path: &str) -> Result<(), String> {
    let target = std::env::current_exe().map_err(|e| e.to_string())?;
    let settings = crate::settings::settings_dir();
    let mut errors = Vec::new();
    for (link, _) in links(&target, &settings)?
        .into_iter()
        .filter(|(_, path)| platform::same_path(path, app_path))
    {
        if let Err(e) = fs::remove_file(&link) {
            if e.kind() != std::io::ErrorKind::NotFound {
                errors.push(format!("Cannot delete {}: {e}", link.display()));
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_link_round_trips_a_unicode_path_with_spaces() {
        let dir = tempfile::tempdir().unwrap();
        let target = std::env::current_exe().unwrap();
        let app = r"C:\Test Apps\ブラウザ\brave.exe";
        let link = dir.path().join("Renamed shortcut.lnk");
        let args = format!("--launch {}", cmdline::quote_arg(app));
        windows_shortcuts::create(
            &link,
            &target,
            &args,
            &target,
            "Test link",
            windows_shortcuts::DESKTOP_APP_ID,
        )
        .unwrap();
        let host = install_script(dir.path()).unwrap();
        let prefix = windows_shortcuts::shortcut_prefix(&target, dir.path());
        upgrade_shortcut(&link, app, &host, &launch_arguments(&prefix, app), true).unwrap();
        let name: Vec<_> = link.as_os_str().encode_wide().chain(Some(0)).collect();
        windows_shortcuts::with_link(|link| {
            let file: IPersistFile = link.cast()?;
            // SAFETY: name is NUL-terminated and outlives Load.
            unsafe { file.Load(PCWSTR(name.as_ptr()), STGM_READWRITE)? };
            assert!(!windows_shortcuts::set_app_id(
                &link,
                TUNNELED_SHORTCUT_APP_ID
            )?);
            Ok(())
        })
        .unwrap();
        let (saved_target, saved_args) = windows_shortcuts::read(&link).unwrap();
        assert!(windows_shortcuts::same_target(&saved_target, &host));
        let saved_launch =
            windows_shortcuts::tunneled_args(&saved_target, &saved_args, &target, dir.path())
                .unwrap();
        assert_eq!(launch_path(saved_launch).as_deref(), Some(app));
        assert!(launch_path(&format!("{args} --extra")).is_none());
        fs::remove_file(&link).unwrap();
    }
}
