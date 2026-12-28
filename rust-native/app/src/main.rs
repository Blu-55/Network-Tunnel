//! Network Tunnel — native Windows entry point.
//!
//! Command line flags kept from 2.0.1: `--tray` (start hidden in the tray,
//! used by the Startup entry) and `--auto-on` (connecting immediately, used
//! when the app relaunches itself elevated). Unknown arguments are ignored.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("Network Tunnel is a Windows application.");
}

#[cfg(windows)]
fn main() {
    use network_tunnel::win::{platform::WinPlatform, single, window};
    use std::sync::Arc;
    use std::time::Duration;

    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let launch = if args.iter().any(|arg| arg == "--launch") {
        match args.as_slice() {
            [flag, path]
                if flag == "--launch" && path.to_str().is_some_and(single::valid_launch_path) =>
            {
                path.to_str().map(str::to_owned)
            }
            _ => {
                shortcut_error("The shortcut must specify one valid app executable path.");
                return;
            }
        }
    } else {
        None
    };
    let auto_on = args.iter().any(|a| a == "--auto-on");
    let in_tray = args.iter().any(|a| a == "--tray");

    // A panic on the GUI or engine thread must not be silent in a GUI-subsystem
    // process; append it to the error log (bounded by the same rotation rules
    // as the rest of the app through this tiny helper).
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        let dir = network_tunnel::settings::settings_dir();
        let _ = std::fs::create_dir_all(&dir);
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("error.log"))
        {
            let _ = writeln!(f, "[{secs}] panic on thread {name}: {info}");
        }
    }));

    // Single instance. After an elevated relaunch the previous (unelevated)
    // copy needs a moment to release the mutex, so `--auto-on` retries for up
    // to 5 seconds like 2.0.1 did. A normal second launch asks the running
    // instance to show its window instead.
    let guard = if auto_on {
        let mut acquired = None;
        for _ in 0..25 {
            if let Some(g) = single::acquire() {
                acquired = Some(g);
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        acquired
    } else {
        single::acquire()
    };
    let Some(_guard) = guard else {
        // Another instance owns the engine. Ask it to show its window over the
        // per-session named pipe; the running copy may still be starting its
        // listener, so retry briefly. If no pipe answers (for example during
        // startup before the listener exists), fall back to addressing the
        // main window directly.
        let request = launch.map_or(single::Request::Show, single::Request::Launch);
        let mut notified = false;
        for _ in 0..50 {
            if single::notify_existing(&request) {
                notified = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !notified {
            if matches!(request, single::Request::Launch(_)) {
                shortcut_error("Could not reach Network Tunnel. If it is running as administrator, exit it from the tray and open it normally before trying the shortcut again.");
                return;
            }
            for _ in 0..10 {
                if window::show_main_window() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        return;
    };

    let platform = Arc::new(WinPlatform::new());
    if let Err(error) = window::set_taskbar_identity() {
        use network_tunnel::platform::Platform;
        platform.app_log(&format!("Could not set the taskbar identity: {error}"));
    }
    network_tunnel::app::run(platform, auto_on, in_tray || launch.is_some(), launch);
}

#[cfg(windows)]
fn shortcut_error(message: &str) {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let text = network_tunnel::win::wide(message);
    // SAFETY: text and title are valid NUL-terminated strings.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("Network Tunnel shortcut"),
            MB_OK | MB_ICONERROR,
        )
    };
}
