use super::*;

impl Engine {
    fn shortcut_supported(&self, app: &AppEntry) -> bool {
        app.aumid.as_deref().is_none_or(str::is_empty) && self.platform.is_chromium_app(&app.path)
    }

    pub(super) fn refresh_shortcuts(&mut self) {
        if self.settings.apps.is_empty() {
            self.shortcuts.clear();
            return;
        }
        let found = match self.platform.shortcut_paths(&self.settings.apps) {
            Ok(found) => found,
            Err(error) => {
                self.platform.app_log(&error);
                return;
            }
        };
        self.shortcuts = self
            .settings
            .apps
            .iter()
            .filter(|app| self.shortcut_supported(app))
            .map(|app| {
                let exists = found
                    .iter()
                    .any(|path| platform::same_path(path, &app.path));
                (app.path.clone(), exists)
            })
            .collect();
    }

    pub(super) fn listed_app(&self, path: &str) -> Option<AppEntry> {
        self.settings
            .apps
            .iter()
            .find(|app| platform::same_path(&app.path, path))
            .cloned()
    }

    pub(super) fn change_shortcut(&mut self, path: &str, create: bool) {
        let Some(app) = self.listed_app(path) else {
            return;
        };
        if !self.shortcut_supported(&app) {
            return;
        }
        let result = if create {
            self.platform.create_shortcut(&app)
        } else {
            self.platform.delete_shortcuts(&app.path)
        };
        self.refresh_shortcuts();
        self.emit_state();
        if let Err(error) = result {
            self.notice(error);
        }
    }

    pub(super) fn request_launch(&mut self, path: &str, now: Instant) {
        let Some(app) = self.listed_app(path) else {
            self.notice("This app is no longer in your selected apps list.");
            return;
        };
        if !self.shortcut_supported(&app) {
            self.notice("Tunneled shortcuts are unavailable for this app.");
            return;
        }
        if self.platform.is_admin()
            || self.settings.admin_required()
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.meta.id == "goodbyedpi")
        {
            self.notice("This shortcut cannot open an app as administrator. Use a proxy tool with a normal, non-elevated Network Tunnel window.");
            return;
        }
        if matches!(
            self.state,
            EngineState::Stopping
                | EngineState::WaitingForUser
                | EngineState::ElevationPending
                | EngineState::ShuttingDown
        ) || self.quit_requested
        {
            self.notice("The tunnel is busy. Try the shortcut again in a moment.");
            return;
        }
        if !self.dialogs.is_empty() {
            self.events.push(Event::ShowWindow);
            return;
        }
        match self.state {
            EngineState::On => self.launch_from_shortcut(app, None),
            EngineState::Starting => {
                if let Some(path) = &self.pending_launch {
                    if !platform::same_path(path, &app.path) {
                        self.notice("Another shortcut is waiting for the tunnel. Try again when it connects.");
                    }
                } else if let Some(start) = self.pending.as_mut() {
                    start.keep_open = true;
                    self.pending_launch = Some(app.path);
                }
            }
            EngineState::Off => {
                self.pending_launch = Some(app.path);
                self.begin_connect(true, now);
                if self.state != EngineState::Starting {
                    self.pending_launch = None;
                }
            }
            _ => {}
        }
    }

    pub(super) fn launch_from_shortcut(
        &mut self,
        app: AppEntry,
        confirmed: Option<(u64, ProcessIdentity)>,
    ) {
        let Some(session) = self.session.as_ref().filter(|session| {
            self.state == EngineState::On
                && confirmed.is_none_or(|(generation, _)| generation == session.generation)
        }) else {
            return;
        };
        if self.platform.is_admin() {
            self.notice("This shortcut cannot open an app as administrator.");
            return;
        }
        let generation = session.generation;
        let flag = session.proxy_flag.clone();
        let mut existing_browser = false;
        let result = if session.mode == Mode::Whole {
            self.platform
                .start_app(&app.path, &shortcut_window_args(&app.path), None)
        } else {
            let Some(name) = Path::new(&app.path).file_name().and_then(|n| n.to_str()) else {
                self.notice("The shortcut's app path is invalid.");
                return;
            };
            let mut processes = match self.platform.shortcut_processes(&app.path, name) {
                Ok(processes) => processes,
                Err(error) => {
                    self.notice(error);
                    return;
                }
            };
            processes.retain(|p| is_main_process(&p.command_line));
            let session = self.session.as_mut().expect("active session");
            for process in &processes {
                // Leave these processes alone while the prompt is open and if it is cancelled.
                session.seen.insert(process.identity());
                session.pending_new.remove(&process.pid);
            }

            let untunneled: Vec<_> = processes
                .iter()
                .filter(|p| !has_exact_flag(&p.command_line, &flag))
                .collect();
            if processes
                .iter()
                .any(|p| conflicting_proxy(&p.command_line, &flag))
            {
                self.notice(format!(
                    "{} is already using a different proxy setting. Its windows were left alone.",
                    app.label
                ));
                return;
            }
            match untunneled.as_slice() {
                [] => {
                    let mut args = vec![flag];
                    if let Some(process) = processes.iter().min_by_key(|p| p.created) {
                        existing_browser = true;
                        self.platform.allow_app_foreground(process.pid);
                        // Chromium routes a new window to the existing browser by
                        // user data directory. Keep that profile when it is explicit.
                        args.extend(
                            cmdline::split_args(&process.command_line)
                                .into_iter()
                                .filter(|arg| {
                                    arg.starts_with("--user-data-dir=")
                                        || arg.starts_with("--profile-directory=")
                                }),
                        );
                    }
                    args.extend(shortcut_window_args(&app.path));
                    self.platform.start_app(&app.path, &args, None)
                }
                [process]
                    if processes.len() == 1
                        && confirmed == Some((generation, process.identity())) =>
                {
                    let mut args =
                        cmdline::command_line_args(&process.command_line, Some(&process.exe_path));
                    let before = args.len();
                    args.retain(|arg| {
                        let name = arg.split('=').next().unwrap_or(arg);
                        !matches!(name, "--no-startup-window" | "--silent-launch")
                    });
                    let background = args.len() != before;
                    args.push(flag);
                    if background {
                        args.extend(shortcut_window_args(&app.path));
                    }
                    self.restart_app(process, &app, &args, false)
                }
                [process] if processes.len() == 1 && confirmed.is_none() => {
                    self.enqueue_dialog(
                        format!("{} is already running without the tunnel. Restart it to open it through the tunnel?", app.label),
                        DialogButtons::RestartCancel,
                        Continuation::ShortcutRestart { generation, app, identity: process.identity() },
                    );
                    return;
                }
                _ => {
                    self.notice(format!(
                        "Close the other running instances of {} and try the shortcut again.",
                        app.label
                    ));
                    return;
                }
            }
        };
        match result {
            Ok(Some(identity)) => {
                if !existing_browser {
                    self.platform.allow_app_foreground(identity.pid);
                }
                self.session
                    .as_mut()
                    .expect("active session")
                    .seen
                    .insert(identity);
            }
            Ok(None) => {}
            Err(error) => self.notice(format!(
                "Could not open {} through the tunnel.\n\n{error}",
                app.label
            )),
        }
    }
}

fn shortcut_window_args(app_path: &str) -> Vec<String> {
    let browser = Path::new(app_path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let new_tab = match browser.as_str() {
        "brave.exe" => "brave://newtab/",
        "chrome.exe" | "chromium.exe" => "chrome://newtab/",
        "msedge.exe" => "edge://newtab/",
        _ => return vec!["--new-window".into()],
    };
    // A URL gives an existing Chromium singleton something to open even if it
    // started in the background without a browser window.
    vec!["--new-window".into(), new_tab.into()]
}

fn conflicting_proxy(command_line: &str, flag: &str) -> bool {
    cmdline::split_args(command_line).iter().any(|arg| {
        let name = arg.split('=').next().unwrap_or(arg);
        matches!(
            name,
            "--proxy-server" | "--proxy-pac-url" | "--proxy-auto-detect" | "--no-proxy-server"
        ) && arg != flag
    })
}
