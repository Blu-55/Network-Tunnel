//! Network Tunnel per-user installer and uninstaller.
//!
//! Built by `cargo xtask installer` (or `cargo xtask all`) which embeds the
//! staged, verified `NetworkTunnel.exe` and `THIRD-PARTY-NOTICES.txt` into this
//! executable. The installer itself is a small native eframe window:
//!
//! * Install (default): copies the app once to
//!   `%LOCALAPPDATA%\Programs\NetworkTunnel`, creates a Start Menu shortcut
//!   (and an optional Desktop shortcut), and registers an uninstall entry
//!   under `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall`.
//!   No administrator rights are required.
//! * Uninstall (`--uninstall`, or the copied `NetworkTunnel-Uninstall.exe`):
//!   removes the shortcuts, the uninstall entry, and the installed files.
//!   Settings in `%APPDATA%\NetworkTunnel` are kept
//!   unless the user explicitly ticks "Also delete my settings and logs".
//!
//! When the uninstaller runs from inside the install folder it first copies
//! itself to `%TEMP%` so the install folder (including the original
//! uninstaller) can be removed completely. The temporary copy schedules its
//! own deletion with `MoveFileExW(..., MOVEFILE_DELAY_UNTIL_REBOOT)` when
//! Windows permits it.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("Network Tunnel Setup is a Windows installer.");
}

#[cfg(windows)]
fn main() {
    setup::main();
}

#[cfg(windows)]
#[path = "../../windows-shortcuts.rs"]
mod windows_shortcuts;

#[cfg(windows)]
mod setup {
    use super::windows_shortcuts;
    use eframe::egui::{
        self, Align, Color32, FontId, Layout, Margin, RichText, Stroke, TextStyle, Vec2,
    };
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::io::{self, Read};
    use std::path::{Path, PathBuf};

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, HWND};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WRITE, REG_DWORD,
        REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    };
    use windows::Win32::UI::Shell::SHGetFolderPathW;

    /// Compressed staged executable (empty in payload-less builds).
    const APP_PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/app_payload.bin"));
    /// Expected SHA-256 of the uncompressed executable ("" when empty).
    const APP_SHA256: &str = env!("NT_APP_SHA256");
    const NOTICES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/notices.txt"));
    const VERSION: &str = env!("CARGO_PKG_VERSION");

    const UNINSTALL_KEY: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\NetworkTunnel";
    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const RUN_VALUE: &str = "NetworkTunnel";
    const CSIDL_PROGRAMS: u32 = 0x0002;
    const CSIDL_FLAG_CREATE: u32 = 0x8000;

    // ------------------------------------------------------------------ paths

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn local_appdata() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .unwrap_or_else(std::env::temp_dir)
                    .join("AppData")
                    .join("Local")
            })
    }

    fn roaming_appdata() -> PathBuf {
        std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| local_appdata().join("Roaming"))
    }

    fn default_install_dir() -> PathBuf {
        local_appdata().join("Programs").join("NetworkTunnel")
    }

    /// Settings/logs folder used by the app (`%APPDATA%\NetworkTunnel`).
    fn settings_dir() -> PathBuf {
        roaming_appdata().join("NetworkTunnel")
    }

    // --------------------------------------------------------------- helpers

    fn write_atomic(
        path: &Path,
        write_temp: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        let tmp = path.with_extension("tmp-install");
        let result = write_temp(&tmp).and_then(|()| fs::rename(&tmp, path));
        if let Err(e) = result {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "Cannot write {}: {e}\n\nIf Network Tunnel is running, exit it from the tray and try again.",
                path.display()
            ));
        }
        Ok(())
    }

    fn write_app_payload(
        path: &Path,
        payload: &[u8],
        size: u64,
        expected_hash: &str,
    ) -> io::Result<()> {
        let mut decoded = flate2::bufread::ZlibDecoder::new(payload).take(size + 1);
        let written = io::copy(&mut decoded, &mut fs::File::create(path)?)?;
        if written == size {
            let mut hash = Sha256::new();
            io::copy(&mut fs::File::open(path)?, &mut hash)?;
            if format!("{:x}", hash.finalize()) == expected_hash {
                return Ok(());
            }
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The installer's embedded program failed its integrity check.",
        ))
    }

    #[cfg(test)]
    #[test]
    fn payload_integrity_failure_preserves_installed_executable() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("NetworkTunnel.exe");
        let bytes = b"MZ test payload";
        let hash = format!("{:x}", Sha256::digest(bytes));
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(bytes).unwrap();
        let payload = encoder.finish().unwrap();

        write_atomic(&path, |tmp| {
            write_app_payload(tmp, &payload, bytes.len() as u64, &hash)
        })
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);

        let err = write_atomic(&path, |tmp| {
            write_app_payload(tmp, &payload, bytes.len() as u64, "wrong hash")
        })
        .unwrap_err();
        assert!(err.contains("failed its integrity check"), "{err}");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!path.with_extension("tmp-install").exists());
    }

    /// Removes a file we own; a missing file is fine.
    fn remove_owned_file(path: &Path) -> Result<(), String> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "Cannot remove {}: {e}\n\nIf Network Tunnel is running, exit it from the tray and try again.",
                path.display()
            )),
        }
    }

    fn known_folder(csidl: u32) -> Result<PathBuf, String> {
        let mut buf = [0u16; 260];
        // SAFETY: `buf` is a valid MAX_PATH buffer; SHGetFolderPathW writes a
        // NUL-terminated path and creates the folder because of the CREATE flag.
        unsafe {
            SHGetFolderPathW(
                HWND::default(),
                (csidl | CSIDL_FLAG_CREATE) as i32,
                HANDLE::default(),
                0,
                &mut buf,
            )
        }
        .map_err(|e| format!("Cannot find the Windows folder 0x{csidl:04x}: {e}"))?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }

    fn start_menu_shortcut() -> Result<PathBuf, String> {
        Ok(known_folder(CSIDL_PROGRAMS)?.join("Network Tunnel.lnk"))
    }

    fn desktop_shortcut() -> Result<PathBuf, String> {
        Ok(windows_shortcuts::desktop()?.join("Network Tunnel.lnk"))
    }

    // ------------------------------------------------------------- shortcuts

    fn create_shortcut(lnk: &Path, target: &Path, description: &str) -> Result<(), String> {
        windows_shortcuts::create(
            lnk,
            target,
            "",
            target,
            description,
            windows_shortcuts::DESKTOP_APP_ID,
        )
    }

    fn shortcut_points_to(lnk: &Path, target: &Path) -> bool {
        windows_shortcuts::read(lnk)
            .is_some_and(|(path, _)| windows_shortcuts::same_target(&path, target))
    }

    // -------------------------------------------------------------- registry

    fn set_reg_strings(
        subkey: &str,
        values: &[(&str, String)],
        dwords: &[(&str, u32)],
    ) -> Result<(), String> {
        let sub_w = wide(subkey);
        let mut hkey = HKEY::default();
        // SAFETY: NUL-terminated subkey, valid out-pointer, no security
        // attributes needed for the current-user key. The returned key is
        // closed below.
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub_w.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!(
                "Cannot open registry key HKCU\\{subkey}: Windows error {}",
                rc.0
            ));
        }
        let mut first_error: Option<String> = None;
        for (name, value) in values {
            let name_w = wide(name);
            let value_w = wide(value);
            // SAFETY: REG_SZ data is the NUL-terminated UTF-16 value; byte
            // length includes the terminator.
            let bytes = unsafe {
                std::slice::from_raw_parts(value_w.as_ptr() as *const u8, value_w.len() * 2)
            };
            // SAFETY: open key with write access; name and data are live.
            let rc =
                unsafe { RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), 0, REG_SZ, Some(bytes)) };
            if rc != ERROR_SUCCESS && first_error.is_none() {
                first_error = Some(format!("Cannot write {name}: Windows error {}", rc.0));
            }
        }
        for (name, value) in dwords {
            let name_w = wide(name);
            let bytes = value.to_le_bytes();
            // SAFETY: open key with write access; REG_DWORD data is 4 bytes.
            let rc = unsafe {
                RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), 0, REG_DWORD, Some(&bytes))
            };
            if rc != ERROR_SUCCESS && first_error.is_none() {
                first_error = Some(format!("Cannot write {name}: Windows error {}", rc.0));
            }
        }
        // SAFETY: key was opened by RegCreateKeyExW above.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn delete_reg_tree(subkey: &str) -> Result<(), String> {
        let sub_w = wide(subkey);
        // SAFETY: NUL-terminated subkey under HKCU; deletes only our own key.
        let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(sub_w.as_ptr())) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!(
                "Cannot remove registry key HKCU\\{subkey}: Windows error {}",
                rc.0
            ))
        }
    }

    fn delete_run_value(exe: &Path) -> Result<(), String> {
        let key_w = wide(RUN_KEY);
        let name_w = wide(RUN_VALUE);
        let expected = wide(&format!("\"{}\" --tray", exe.display()));
        let mut current = vec![0u16; expected.len()];
        let mut bytes = (current.len() * 2) as u32;
        // SAFETY: the UTF-16 inputs and the bounded output buffer are valid.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key_w.as_ptr()),
                PCWSTR(name_w.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(current.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if rc != ERROR_SUCCESS
            || !String::from_utf16_lossy(&current)
                .eq_ignore_ascii_case(&String::from_utf16_lossy(&expected))
        {
            return Ok(());
        }
        let mut key = HKEY::default();
        // SAFETY: NUL-terminated key path, valid out-pointer.
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(key_w.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut key,
            )
        };
        if rc != ERROR_SUCCESS {
            return Ok(()); // key does not exist: nothing to clean
        }
        // SAFETY: open key with write access and a NUL-terminated value name.
        let rc = unsafe { RegDeleteValueW(key, PCWSTR(name_w.as_ptr())) };
        // SAFETY: key was opened above.
        unsafe {
            let _ = RegCloseKey(key);
        }
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!(
                "Cannot remove the startup entry: Windows error {}",
                rc.0
            ))
        }
    }

    // -------------------------------------------------------------- install

    fn install(desktop_shortcut_wanted: bool) -> Result<String, String> {
        if APP_PAYLOAD.is_empty() {
            return Err(
                "This installer was built without the Network Tunnel program inside it.\n\nBuild it with `cargo xtask all` (from the rust-native folder)."
                    .into(),
            );
        }
        let app_size = env!("NT_APP_SIZE")
            .parse::<u64>()
            .expect("embedded app size");
        let dir = default_install_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let exe = dir.join("NetworkTunnel.exe");
        write_atomic(&exe, |tmp| {
            write_app_payload(tmp, APP_PAYLOAD, app_size, APP_SHA256)
        })?;
        write_atomic(&dir.join("THIRD-PARTY-NOTICES.txt"), |tmp| {
            fs::write(tmp, NOTICES)
        })?;

        // Copy this installer next to the app as the uninstaller.
        let me =
            std::env::current_exe().map_err(|e| format!("Cannot locate the installer: {e}"))?;
        let me_size = fs::metadata(&me)
            .map_err(|e| format!("Cannot read the installer: {e}"))?
            .len();
        let uninstaller = dir.join("NetworkTunnel-Uninstall.exe");
        if !same_file(&me, &uninstaller) {
            write_atomic(&uninstaller, |tmp| fs::copy(&me, tmp).map(|_| ()))?;
        }

        let mut notes: Vec<String> = Vec::new();
        let start_menu = start_menu_shortcut()?;
        create_shortcut(&start_menu, &exe, "Network Tunnel")?;
        if desktop_shortcut_wanted {
            match desktop_shortcut().and_then(|lnk| create_shortcut(&lnk, &exe, "Network Tunnel")) {
                Ok(()) => {}
                Err(e) => notes.push(format!("The Desktop shortcut could not be created: {e}")),
            }
        }

        let exe_text = exe.to_string_lossy().into_owned();
        let dir_text = dir.to_string_lossy().into_owned();
        let uninstaller_text = uninstaller.to_string_lossy().into_owned();
        let uninstall_cmd = format!("\"{uninstaller_text}\" --uninstall");
        let estimated_kb = ((app_size + me_size) / 1024) as u32;
        let values: Vec<(&str, String)> = vec![
            ("DisplayName", "Network Tunnel".to_string()),
            ("DisplayVersion", VERSION.to_string()),
            ("Publisher", "Network Tunnel".to_string()),
            ("DisplayIcon", format!("\"{exe_text}\"")),
            ("InstallLocation", dir_text.clone()),
            ("UninstallString", uninstall_cmd),
        ];
        let dwords: Vec<(&str, u32)> = vec![
            ("NoModify", 1),
            ("NoRepair", 1),
            ("EstimatedSize", estimated_kb),
        ];
        set_reg_strings(UNINSTALL_KEY, &values, &dwords)?;

        let mut msg = format!(
            "Network Tunnel {VERSION} is installed for your Windows account.\n\nLocation: {dir_text}\n\nStart it from the Start Menu{}. You can remove it later from Windows Settings > Apps or with the uninstaller in the install folder.",
            if desktop_shortcut_wanted { " or the Desktop shortcut" } else { "" }
        );
        for n in notes {
            msg.push_str("\n\n");
            msg.push_str(&n);
        }
        Ok(msg)
    }

    fn same_file(a: &Path, b: &Path) -> bool {
        match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&y.as_os_str().to_string_lossy()),
            _ => false,
        }
    }

    /// Schedules deletion of the relocated temporary uninstaller copy. This
    /// requires nothing of the user; if Windows refuses (no elevation), the
    /// file is tiny and lives in %TEMP% until the user's normal cleanup.
    fn schedule_self_delete(path: &Path) {
        let path_w = wide(&path.to_string_lossy());
        // SAFETY: NUL-terminated source path and null destination; only marks
        // this temp file for deletion on the next restart.
        unsafe {
            let _ = windows::Win32::Storage::FileSystem::MoveFileExW(
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                windows::Win32::Storage::FileSystem::MOVEFILE_DELAY_UNTIL_REBOOT,
            );
        }
    }

    // ------------------------------------------------------------ uninstall

    fn uninstall(
        install_dir: &Path,
        delete_settings: bool,
        temp_self: Option<&Path>,
    ) -> Result<String, String> {
        if settings_dir().join("session.json").exists() {
            return Err("A proxy recovery journal is present. Open and exit Network Tunnel before uninstalling.".into());
        }
        // If the installed app is running, stop before changing registration
        // or removing its uninstaller. Windows refuses to delete its image.
        let exe = install_dir.join("NetworkTunnel.exe");
        remove_owned_file(&exe)?;
        let mut errors: Vec<String> = Vec::new();
        let push = |r: Result<(), String>, errors: &mut Vec<String>| {
            if let Err(e) = r {
                errors.push(e);
            }
        };

        // Shortcuts we created.
        for lnk in [start_menu_shortcut(), desktop_shortcut()]
            .into_iter()
            .flatten()
        {
            if shortcut_points_to(&lnk, &exe) {
                push(remove_owned_file(&lnk), &mut errors);
            }
        }
        let launcher = install_dir.join(windows_shortcuts::LEGACY_SHORTCUT_LAUNCHER);
        let settings = settings_dir();
        match windows_shortcuts::desktop_links(|target, args| {
            windows_shortcuts::tunneled_args(target, args, &exe, &settings).map(|_| ())
        }) {
            Ok(links) => {
                for (link, _) in links {
                    push(remove_owned_file(&link), &mut errors);
                }
            }
            Err(error) => push(Err(error), &mut errors),
        }
        push(remove_owned_file(&launcher), &mut errors);
        // Autostart entry points at the executable we are removing.
        push(delete_run_value(&exe), &mut errors);
        push(
            remove_owned_file(&install_dir.join("THIRD-PARTY-NOTICES.txt")),
            &mut errors,
        );

        if delete_settings {
            let settings = settings_dir();
            if settings.exists() {
                if let Err(e) = fs::remove_dir_all(&settings) {
                    push(
                        Err(format!("Cannot remove {}: {e}", settings.display())),
                        &mut errors,
                    );
                }
            }
        }

        if errors.is_empty() {
            remove_owned_file(&install_dir.join("NetworkTunnel-Uninstall.exe"))?;
            delete_reg_tree(UNINSTALL_KEY)?;
        }

        if !errors.is_empty() {
            return Err(errors.join("\n\n"));
        }
        if let Some(tmp) = temp_self {
            schedule_self_delete(tmp);
        }
        let leftover = fs::remove_dir(install_dir).is_err() && install_dir.exists();
        let mut msg = String::from("Network Tunnel was removed from this PC.");
        if !delete_settings {
            msg.push_str("\n\nYour settings and logs were kept in:\n");
            msg.push_str(&settings_dir().to_string_lossy());
        } else {
            msg.push_str("\n\nYour Network Tunnel settings and logs were deleted.");
        }
        if leftover {
            msg.push_str(&format!(
                "\n\nOther files that Network Tunnel did not create were left in:\n{}",
                install_dir.display()
            ));
        }
        Ok(msg)
    }

    // ---------------------------------------------------------- entry logic

    fn relocate_and_continue() -> Result<(), String> {
        let me =
            std::env::current_exe().map_err(|e| format!("Cannot locate the uninstaller: {e}"))?;
        let tmp = std::env::temp_dir().join(format!(
            "NetworkTunnel-Uninstall-{}.exe",
            std::process::id()
        ));
        fs::copy(&me, &tmp)
            .map_err(|e| format!("Cannot prepare the uninstaller in {}: {e}", tmp.display()))?;
        std::process::Command::new(&tmp)
            .arg("--uninstall")
            .arg("--relocated")
            .spawn()
            .map_err(|e| format!("Cannot start the uninstaller: {e}"))?;
        Ok(())
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let flag = |name: &str| args.iter().any(|a| a == name);
        let uninstall_mode = flag("--uninstall") || flag("/uninstall");
        let install_dir = default_install_dir();
        let mut temp_self = None;
        if uninstall_mode {
            let me = std::env::current_exe().ok();
            let inside = me
                .as_ref()
                .map(|m| same_file(m, &install_dir.join("NetworkTunnel-Uninstall.exe")))
                .unwrap_or(false);
            if inside {
                if let Err(e) = relocate_and_continue() {
                    show_fatal(&e);
                }
                return;
            }
            if flag("--relocated") {
                temp_self = me.filter(|path| {
                    path.parent() == Some(std::env::temp_dir().as_path())
                        && path.file_name().is_some_and(|name| {
                            name.to_string_lossy()
                                .starts_with("NetworkTunnel-Uninstall-")
                        })
                });
            }
        }
        let mode = if uninstall_mode {
            Mode::Uninstall {
                install_dir,
                temp_self,
            }
        } else {
            Mode::Install
        };
        run_gui(mode);
    }

    fn show_fatal(message: &str) {
        // A setup failure before the GUI can start is reported with a plain
        // message box (no console in a GUI-subsystem build).
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text = wide(message);
        let title = wide("Network Tunnel Setup");
        // SAFETY: both strings are NUL-terminated and live for the call.
        unsafe {
            MessageBoxW(
                HWND::default(),
                PCWSTR(text.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    // ------------------------------------------------------------------ GUI

    const BG: Color32 = Color32::from_rgb(0x07, 0x12, 0x0D);
    const CARD: Color32 = Color32::from_rgb(0x0E, 0x1D, 0x16);
    const BORDER: Color32 = Color32::from_rgb(0x1E, 0x3A, 0x2C);
    const TEXT: Color32 = Color32::from_rgb(0xE6, 0xF4, 0xEC);
    const MUTED: Color32 = Color32::from_rgb(0x8F, 0xA9, 0x9A);
    const ACCENT: Color32 = Color32::from_rgb(0x22, 0xC5, 0x5E);
    const ACCENT_DARK: Color32 = Color32::from_rgb(0x15, 0x80, 0x3D);
    const DANGER: Color32 = Color32::from_rgb(0xF8, 0x71, 0x71);

    enum Mode {
        Install,
        Uninstall {
            install_dir: PathBuf,
            temp_self: Option<PathBuf>,
        },
    }

    enum Stage {
        Ready,
        Done(Result<String, String>),
    }

    struct SetupApp {
        mode: Mode,
        desktop_shortcut: bool,
        delete_settings: bool,
        stage: Stage,
    }

    fn run_gui(mode: Mode) {
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("Network Tunnel Setup")
                .with_inner_size([540.0, 380.0])
                .with_min_inner_size([540.0, 380.0])
                .with_resizable(false),
            centered: true,
            ..Default::default()
        };
        let _ = eframe::run_native(
            "Network Tunnel Setup",
            options,
            Box::new(move |cc| {
                configure(&cc.egui_ctx);
                Ok(Box::new(SetupApp {
                    mode,
                    desktop_shortcut: true,
                    delete_settings: false,
                    stage: Stage::Ready,
                }))
            }),
        );
    }

    fn configure(ctx: &egui::Context) {
        ctx.set_theme(egui::Theme::Dark);
        let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = CARD;
        style.visuals.extreme_bg_color = Color32::from_rgb(0x06, 0x0E, 0x0A);
        style.visuals.faint_bg_color = Color32::from_rgb(0x13, 0x27, 0x1E);
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.selection.bg_fill = Color32::from_rgb(0x16, 0x5E, 0x36);
        style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
        let w = &mut style.visuals.widgets;
        w.noninteractive.bg_fill = CARD;
        w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        w.inactive.bg_fill = Color32::from_rgb(0x13, 0x27, 0x1E);
        w.inactive.weak_bg_fill = Color32::from_rgb(0x13, 0x27, 0x1E);
        w.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
        w.hovered.bg_fill = Color32::from_rgb(0x1B, 0x3A, 0x2C);
        w.hovered.weak_bg_fill = Color32::from_rgb(0x1B, 0x3A, 0x2C);
        w.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
        w.active.bg_fill = Color32::from_rgb(0x22, 0x4A, 0x37);
        w.active.weak_bg_fill = Color32::from_rgb(0x22, 0x4A, 0x37);
        w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(13.5));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(13.5));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(22.0));
        ctx.set_style_of(egui::Theme::Dark, style);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Action {
        None,
        Install,
        Uninstall,
        Close,
    }

    impl eframe::App for SetupApp {
        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            let mut action = Action::None;
            let stage = std::mem::replace(&mut self.stage, Stage::Ready);
            let uninstall_dir = match &self.mode {
                Mode::Uninstall { install_dir, .. } => Some(install_dir.clone()),
                Mode::Install => None,
            };
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(Margin::symmetric(26, 22)),
                )
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Network Tunnel")
                            .size(13.0)
                            .color(ACCENT)
                            .strong(),
                    );
                    let heading = match self.mode {
                        Mode::Install => "Install Network Tunnel",
                        Mode::Uninstall { .. } => "Remove Network Tunnel",
                    };
                    ui.label(RichText::new(heading).size(22.0).strong().color(TEXT));
                    ui.label(
                        RichText::new(format!("Version {VERSION} — native Windows build"))
                            .size(12.0)
                            .color(MUTED),
                    );
                    ui.add_space(12.0);

                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(10)
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_min_height(190.0);
                            match &stage {
                                Stage::Ready => {
                                    if let Some(dir) = &uninstall_dir {
                                        self.draw_uninstall_ready(ui, dir, &mut action);
                                    } else {
                                        self.draw_install_ready(ui, &mut action);
                                    }
                                }
                                Stage::Done(result) => self.draw_done(ui, result, &mut action),
                            }
                        });
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !matches!(stage, Stage::Done(_)) && ui.button("Cancel").clicked() {
                            action = Action::Close;
                        }
                    });
                });
            self.stage = stage;

            let ctx = ui.ctx();
            match action {
                Action::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Action::Install => {
                    self.stage = Stage::Done(install(self.desktop_shortcut));
                }
                Action::Uninstall => {
                    if let Mode::Uninstall {
                        install_dir,
                        temp_self,
                    } = &self.mode
                    {
                        let result =
                            uninstall(install_dir, self.delete_settings, temp_self.as_deref());
                        self.stage = Stage::Done(result);
                    }
                }
                Action::None => {}
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    impl SetupApp {
        fn draw_install_ready(&mut self, ui: &mut egui::Ui, action: &mut Action) {
            ui.label(
                RichText::new(
                    "Installs for your Windows account only. Administrator rights are not needed.",
                )
                .size(13.0)
                .color(TEXT),
            );
            ui.add_space(6.0);
            ui.label(RichText::new("Install location").size(11.5).color(MUTED));
            ui.add(
                egui::Label::new(
                    RichText::new(default_install_dir().to_string_lossy().into_owned())
                        .monospace()
                        .size(12.0)
                        .color(TEXT),
                )
                .wrap(),
            );
            ui.add_space(8.0);
            ui.checkbox(&mut self.desktop_shortcut, "Create a Desktop shortcut");
            ui.label(
                RichText::new("A Start Menu shortcut is always created. Windows will list Network Tunnel in Settings > Apps for removal.")
                    .size(11.5)
                    .color(MUTED),
            );
            ui.add_space(10.0);
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Install")
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(ACCENT_DARK)
                    .stroke(Stroke::new(1.0_f32, ACCENT))
                    .min_size(Vec2::new(120.0, 36.0)),
                )
                .clicked()
            {
                *action = Action::Install;
            }
        }

        fn draw_uninstall_ready(
            &mut self,
            ui: &mut egui::Ui,
            install_dir: &Path,
            action: &mut Action,
        ) {
            ui.label(
                RichText::new("This removes Network Tunnel from your Windows account.")
                    .size(13.0)
                    .color(TEXT),
            );
            ui.add_space(4.0);
            ui.label(RichText::new("Install folder").size(11.5).color(MUTED));
            ui.add(
                egui::Label::new(
                    RichText::new(install_dir.to_string_lossy().into_owned())
                        .monospace()
                        .size(12.0)
                        .color(TEXT),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Shortcuts, the startup entry and the installed program files are removed.",
                )
                .size(12.0)
                .color(MUTED),
            );
            ui.add_space(8.0);
            ui.checkbox(
                &mut self.delete_settings,
                "Also delete my Network Tunnel settings and logs",
            );
            ui.label(
                RichText::new(if self.delete_settings {
                    "Settings, window position, logs and the proxy session journal in %APPDATA%\\NetworkTunnel will be deleted."
                } else {
                    "Settings and logs are kept in %APPDATA%\\NetworkTunnel and will be reused if you install again."
                })
                .size(11.5)
                .color(MUTED),
            );
            ui.add_space(8.0);
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Uninstall")
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(0x7F, 0x1D, 0x1D))
                    .stroke(Stroke::new(1.0_f32, DANGER))
                    .min_size(Vec2::new(130.0, 36.0)),
                )
                .clicked()
            {
                *action = Action::Uninstall;
            }
        }

        fn draw_done(
            &self,
            ui: &mut egui::Ui,
            result: &Result<String, String>,
            action: &mut Action,
        ) {
            match result {
                Ok(msg) => {
                    ui.label(RichText::new("Done").size(16.0).strong().color(ACCENT));
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(msg).size(13.0).color(TEXT)).wrap());
                }
                Err(msg) => {
                    ui.label(
                        RichText::new("Something went wrong")
                            .size(16.0)
                            .strong()
                            .color(DANGER),
                    );
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(msg).size(13.0).color(TEXT)).wrap());
                }
            }
            ui.add_space(12.0);
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Close")
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(ACCENT_DARK)
                    .stroke(Stroke::new(1.0_f32, ACCENT))
                    .min_size(Vec2::new(100.0, 34.0)),
                )
                .clicked()
            {
                *action = Action::Close;
            }
        }
    }
}
