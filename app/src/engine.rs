//! Tunnel lifecycle state machine. One `Engine` is owned by one worker thread;
//! the GUI, tray and helper threads only send [`Command`]s and receive
//! [`Event`]s. Every Windows side effect goes through [`Platform`], so the
//! whole state machine is testable with an in-memory mock.

use crate::backend::{self, BackendMetadata, BackendPlan};
use crate::cmdline;
use crate::model::{self, AppEntry, Mode, ProxyAddress, Settings, APP_VERSION};
use crate::platform::{
    self, Platform, PortStatus, ProcessHandle, ProcessIdentity, ProcessInfo, ProxyState,
    RunningApp, SpawnSpec,
};
use crate::settings;
use native_greentunnel::{GtServer, SharedLog};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod shortcuts;

pub const READY_TIMEOUT: Duration = Duration::from_secs(40);
pub const EARLY_EXIT_GRACE: Duration = Duration::from_millis(600);
pub const PACKET_LIVENESS: Duration = Duration::from_secs(3);
pub const PROBE_INTERVAL: Duration = Duration::from_millis(300);
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(300);
pub const HEALTH_INTERVAL: Duration = Duration::from_secs(1);
pub const APP_WATCH_INTERVAL: Duration = Duration::from_millis(500);
const APP_WATCH_FALLBACK_INTERVAL: Duration = Duration::from_secs(3);
pub const APP_RESTART_DELAY: Duration = Duration::from_millis(350);
pub const RESTART_WINDOW: Duration = Duration::from_secs(60);
pub const RESTART_LIMIT: usize = 6;
pub const PROBE_TEST_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineState {
    Off,
    Starting,
    On,
    Stopping,
    WaitingForUser,
    ElevationPending,
    ShuttingDown,
}

impl EngineState {
    pub fn is_off(&self) -> bool {
        matches!(self, EngineState::Off)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogChoice {
    Ok,
    Yes,
    No,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogButtons {
    Ok,
    YesNo,
    YesNoCancel,
    RestartCancel,
    PortActions,
    PortNoSwitch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogRequest {
    pub id: u64,
    pub message: String,
    pub buttons: DialogButtons,
}

/// Commands from the GUI / tray / helper threads to the engine.
#[derive(Debug, Clone)]
pub enum Command {
    Toggle,
    Disconnect {
        can_cancel: bool,
    },
    Quit,
    /// Last resort when the UI has gone away and cannot answer a prompt.
    UiClosed,
    Answer {
        request_id: u64,
        choice: DialogChoice,
    },
    SetPreset(String),
    SetCmd(String),
    SetProxy(String),
    SetMode(Mode),
    SetRestartOpen(bool),
    SetAutoConnect(bool),
    SetMinTray(bool),
    SetExitTray(bool),
    SetAutostart(bool),
    AddApps(Vec<String>),
    RemoveApp(String),
    LaunchApp(String),
    CreateShortcut(String),
    DeleteShortcut(String),
    RefreshShortcuts,
    RefreshRunningApps,
    /// Internal: Windows notified us that a selected application showed a window.
    AppWindowShown(u64, ProcessInfo),
    /// Internal: the informational HTTPS probe finished with a failure.
    InternalProbeFailed(u64),
}

/// Immutable snapshot sent to the GUI after every change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiSnapshot {
    pub state: EngineState,
    pub on: bool,
    pub status_text: String,
    pub sub_text: String,
    pub preset: String,
    pub presets: Vec<String>,
    pub cmd: String,
    pub proxy: String,
    pub mode: Mode,
    pub restart_open: bool,
    pub auto_connect: bool,
    pub min_tray: bool,
    pub exit_tray: bool,
    pub autostart: bool,
    pub apps: Vec<AppEntry>,
    pub shortcuts: BTreeMap<String, bool>,
    pub version: &'static str,
    pub elevation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    State(UiSnapshot),
    Dialog(DialogRequest),
    DialogClosed(u64),
    RunningApps(Vec<RunningApp>),
    BackendStopped { tail: String },
    ShowWindow,
    OpenSettings,
    Exit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    version: u32,
    /// WinINet `ProxyServer` value Network Tunnel wrote for the session.
    target: String,
    /// Proxy state to put back if the process dies before a clean disconnect.
    baseline: ProxyState,
}

struct PendingStart {
    generation: u64,
    started: Instant,
    keep_open: bool,
    mode: Mode,
    preset: String,
    cmd: String,
    proxy_raw: String,
    proxy: Option<ProxyAddress>,
    meta: BackendMetadata,
    backend: Option<ActiveBackend>,
    log_path: std::path::PathBuf,
    baseline: Option<ProxyState>,
    ready_port: Option<u16>,
    probe_host: String,
    last_probe: Option<Instant>,
    exited_at: Option<Instant>,
}

enum ActiveBackend {
    NativeGt { server: GtServer, log: SharedLog },
    Process { handle: Box<dyn ProcessHandle> },
    External,
}

impl ActiveBackend {
    /// `Some(alive)` for a spawned child process; `None` for in-process or
    /// externally managed backends that have no owned process handle.
    fn process_alive(&self) -> Option<bool> {
        match self {
            ActiveBackend::Process { handle } => Some(handle.is_alive()),
            _ => None,
        }
    }

    fn stop(self) {
        match self {
            ActiveBackend::NativeGt { mut server, .. } => server.stop(),
            ActiveBackend::Process { mut handle } => handle.kill(),
            ActiveBackend::External => {}
        }
    }
}

struct Session {
    generation: u64,
    mode: Mode,
    preset: String,
    tool_id: &'static str,
    keep_open: bool,
    proxy_raw: String,
    proxy: Option<ProxyAddress>,
    backend: Option<ActiveBackend>,
    log_path: std::path::PathBuf,
    baseline: Option<ProxyState>,
    applied_proxy: bool,
    proxy_flag: String,
    last_health: Option<Instant>,
    misses: u32,
    test_failed: bool,
    seen: HashSet<ProcessIdentity>,
    ignored: BTreeMap<u32, String>,
    restarts: Vec<Instant>,
    pending_new: BTreeMap<u32, Instant>,
    last_app_scan: Option<Instant>,
    watcher_paused: bool,
    window_watch: Option<Box<dyn Send>>,
    wait_note: String,
}

impl Session {
    fn app_watch_interval(&self) -> Option<Duration> {
        if self.mode != Mode::Apps || self.watcher_paused || self.proxy_flag.is_empty() {
            return None;
        }
        Some(
            if self.window_watch.is_some() && self.pending_new.is_empty() {
                APP_WATCH_FALLBACK_INTERVAL
            } else {
                APP_WATCH_INTERVAL
            },
        )
    }
}

struct StopTarget {
    identity: Option<ProcessIdentity>,
    pid: u32,
    exe_name: String,
    app_path: String,
    label: String,
}

enum Continuation {
    ShortcutRestart {
        generation: u64,
        app: AppEntry,
        identity: ProcessIdentity,
    },
    None,
    AddConfirm {
        path: String,
        label: String,
    },
    Disconnect {
        can_cancel: bool,
        targets: Vec<StopTarget>,
    },
    StartupContinue {
        auto_connect: bool,
    },
    PortConflict {
        port: u16,
        replacement: Option<u16>,
        keep_open: bool,
    },
}

struct ActiveDialog {
    request: DialogRequest,
    continuation: Continuation,
}

pub struct Engine {
    platform: Arc<dyn Platform>,
    settings: Settings,
    settings_path: std::path::PathBuf,
    state: EngineState,
    session: Option<Session>,
    pending: Option<PendingStart>,
    pending_launch: Option<String>,
    shortcuts: BTreeMap<String, bool>,
    dialogs: VecDeque<ActiveDialog>,
    shown_dialog_id: Option<u64>,
    add_queue: VecDeque<String>,
    next_dialog_id: u64,
    generation: u64,
    quit_requested: bool,
    exit_requested: bool,
    events: Vec<Event>,
    self_tx: Sender<Command>,
    startup_auto_on: bool,
    after_disconnect_notice: Option<String>,
    after_disconnect_port: Option<(&'static str, String, u16, bool)>,
    /// True when the loaded settings file predates `AutoConnect` and the value
    /// came from the autostart state; persisted once at startup.
    auto_connect_pending: bool,
}

fn is_main_process(command_line: &str) -> bool {
    !cmdline::split_args(command_line)
        .iter()
        .any(|a| a.starts_with("--type="))
}

fn has_any_proxy_arg(command_line: &str) -> bool {
    cmdline::split_args(command_line)
        .iter()
        .any(|a| a.starts_with("--proxy-server="))
}

fn has_exact_flag(command_line: &str, flag: &str) -> bool {
    !flag.is_empty() && cmdline::split_args(command_line).iter().any(|a| a == flag)
}

fn replace_flag_value(command: &str, port: u16, add_if_missing: bool) -> String {
    let bytes = command.as_bytes();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i == bytes.len() {
            break;
        }
        let start = i;
        let mut quoted = false;
        while i < bytes.len() {
            match bytes[i] {
                b'"' => quoted = !quoted,
                b' ' | b'\t' if !quoted => break,
                _ => {}
            }
            i += 1;
        }
        ranges.push((start, i));
    }
    let mut replacement = None;
    let mut index = 0;
    while index < ranges.len() {
        let (start, end) = ranges[index];
        let token = &command[start..end];
        if let Some(prefix) = token
            .strip_prefix("--port=")
            .or_else(|| token.strip_prefix("-p="))
        {
            let value_start = end - prefix.len();
            replacement = Some((value_start, end));
            break;
        }
        if token == "--port" || token == "-p" {
            if let Some((next_start, next_end)) = ranges.get(index + 1).copied() {
                replacement = Some((next_start, next_end));
            }
            break;
        }
        index += 1;
    }
    if let Some((start, end)) = replacement {
        return format!("{}{port}{}", &command[..start], &command[end..]);
    }
    if !add_if_missing {
        command.to_string()
    } else {
        format!("{command} -p {port}")
    }
}

fn set_proxy_port(settings: &mut Settings, port: u16) -> bool {
    let Some(address) = ProxyAddress::parse(&settings.proxy) else {
        return false;
    };
    let trimmed_end = settings.proxy.trim_end_matches('/').len();
    let old_port = address.port.to_string();
    let Some(port_start) = settings.proxy[..trimmed_end].rfind(&old_port) else {
        return false;
    };
    settings
        .proxy
        .replace_range(port_start..trimmed_end, &port.to_string());

    if settings.preset.starts_with("GreenTunnel") {
        settings.cmd = replace_flag_value(&settings.cmd, port, false);
    } else if settings.preset.starts_with("ByeDPI") {
        let tokens = cmdline::split_args(&settings.cmd);
        let command = if tokens.len() <= 1 {
            format!("{} {}", settings.cmd.trim(), model::BYEDPI_ARGS)
        } else {
            settings.cmd.clone()
        };
        settings.cmd = replace_flag_value(&command, port, true);
    }
    true
}

fn is_new_untunneled_app(session: &Session, info: &ProcessInfo) -> bool {
    is_main_process(&info.command_line)
        && !has_any_proxy_arg(&info.command_line)
        && !session.ignored.contains_key(&info.pid)
}

/// Mirrors the old `'\s*\(.*\)$'` label cleanup: "Brave  (brave.exe)" -> "Brave".
fn strip_label_suffix(label: &str) -> String {
    let trimmed = label.trim();
    if let Some(pos) = trimmed.find(" (") {
        trimmed[..pos].trim_end().to_string()
    } else if trimmed.starts_with('(') {
        String::new()
    } else {
        trimmed.to_string()
    }
}

fn display_canonical(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    match std::fs::canonicalize(trimmed) {
        Ok(full) => {
            let s = full.to_string_lossy().into_owned();
            s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
        }
        Err(_) => trimmed.to_string(),
    }
}

impl Engine {
    fn free_candidate(&self, tool: &str, host: &str, current: u16) -> Option<u16> {
        let candidates: &[u16] = match tool {
            "greentunnel" => &[8000, 8001, 8002, 8010, 8888],
            "byedpi" => &[1080, 1081, 1082, 10800, 10801],
            _ => return None,
        };
        candidates.iter().copied().find(|port| {
            *port != current && self.platform.port_status(host, *port) == PortStatus::Free
        })
    }

    fn show_port_conflict(
        &mut self,
        port: u16,
        replacement: Option<u16>,
        keep_open: bool,
        status: PortStatus,
    ) {
        let message = format!(
            "Port {port} {}.{}",
            match status {
                PortStatus::Listening => "is already used by another program",
                PortStatus::Blocked => "is blocked by Windows",
                PortStatus::Free => "is not listening",
            },
            replacement.map_or_else(
                || " No free preset port is available.".to_string(),
                |next| format!(" Switch to port {next}?")
            )
        );
        self.enqueue_dialog(
            message,
            if replacement.is_some() {
                DialogButtons::PortActions
            } else {
                DialogButtons::PortNoSwitch
            },
            Continuation::PortConflict {
                port,
                replacement,
                keep_open,
            },
        );
    }

    fn check_first_start_ports(&mut self) -> String {
        let mut lines = vec!["Port check finished.".to_string()];
        for preset in model::PRESETS {
            let configured = if preset.name == self.settings.preset {
                self.settings.proxy.as_str()
            } else {
                preset.proxy
            };
            let Some(address) = ProxyAddress::parse(configured) else {
                continue;
            };
            if preset.name.starts_with("Other proxy") {
                lines.push(
                    if self.platform.port_status(&address.host, address.port)
                        == PortStatus::Listening
                    {
                        format!("{}: {} is listening.", preset.name, address.port)
                    } else {
                        format!(
                            "{}: nothing is running on {}. Start your tool before connecting.",
                            preset.name, address.port
                        )
                    },
                );
                continue;
            }
            let bundled_ports: &[u16] = if preset.name.starts_with("GreenTunnel") {
                &[8000, 8001, 8002, 8010, 8888]
            } else if preset.name.starts_with("ByeDPI") {
                &[1080, 1081, 1082, 10800, 10801]
            } else {
                &[]
            };
            let mut candidates = vec![address.port];
            candidates.extend(bundled_ports.iter().copied().filter(|p| *p != address.port));
            let mut chosen = None;
            let mut first_status = PortStatus::Free;
            for (index, port) in candidates.iter().copied().enumerate() {
                let status = self.platform.port_status(&address.host, port);
                if index == 0 {
                    first_status = status;
                }
                if status == PortStatus::Free {
                    chosen = Some(port);
                    break;
                }
            }
            if let Some(port) = chosen {
                self.settings
                    .preset_ports
                    .insert(preset.name.to_string(), port);
                if port == address.port {
                    lines.push(format!("{}: {port} is ready.", preset.name));
                } else {
                    lines.push(format!(
                        "{}: {} is busy; using {port}.",
                        preset.name, address.port
                    ));
                }
            } else {
                lines.push(format!(
                    "{}: no candidate port is available ({} is {:?}).",
                    preset.name, address.port, first_status
                ));
            }
        }
        if let Some(port) = self
            .settings
            .preset_ports
            .get(&self.settings.preset)
            .copied()
        {
            let _ = set_proxy_port(&mut self.settings, port);
        }
        lines.join("\n")
    }

    pub fn new(
        platform: Arc<dyn Platform>,
        settings_path: std::path::PathBuf,
        settings: Settings,
        startup_auto_on: bool,
        self_tx: Sender<Command>,
    ) -> Self {
        Engine {
            platform,
            settings,
            settings_path,
            state: EngineState::Off,
            session: None,
            pending: None,
            pending_launch: None,
            shortcuts: BTreeMap::new(),
            dialogs: VecDeque::new(),
            shown_dialog_id: None,
            add_queue: VecDeque::new(),
            next_dialog_id: 1,
            generation: 0,
            quit_requested: false,
            exit_requested: false,
            events: Vec::new(),
            self_tx,
            startup_auto_on,
            after_disconnect_notice: None,
            after_disconnect_port: None,
            auto_connect_pending: false,
        }
    }

    /// Loads `%APPDATA%\NetworkTunnel\settings.json` (migrating 2.0.1 data),
    /// derives `AutoConnect` from the autostart state when the key was missing,
    /// and creates the engine.
    pub fn load(platform: Arc<dyn Platform>, auto_on_arg: bool, self_tx: Sender<Command>) -> Self {
        let path = platform.data_file("settings.json");
        let outcome = settings::load_from(&path);
        let mut loaded = outcome.settings;
        if let Some(note) = &outcome.note {
            platform.app_log(note);
        }
        if outcome.auto_connect_missing && platform.autostart_enabled() {
            loaded.auto_connect = true;
        }
        let mut engine = Engine::new(platform, path, loaded, auto_on_arg, self_tx);
        engine.auto_connect_pending = outcome.auto_connect_missing;
        engine
    }

    // ---------------------------------------------------------------- startup

    pub fn startup(&mut self, now: Instant) {
        self.startup_with_launch(now, None);
    }

    fn startup_with_launch(&mut self, now: Instant, launch: Option<String>) {
        self.recover_session_journal();
        self.repair_stale_proxy(true);
        self.refresh_shortcuts();
        self.emit_state();
        let want_auto = self.startup_auto_on || self.settings.auto_connect;
        let settings_changed = self.auto_connect_pending;
        if settings_changed {
            self.auto_connect_pending = false;
            self.save_settings();
        }
        let first_port_check = !self.settings.port_check_done;
        let port_report = first_port_check.then(|| self.check_first_start_ports());
        if first_port_check {
            self.settings.port_check_done = true;
            self.save_settings();
        }
        if let Some(path) = launch {
            self.request_launch(&path, now);
        } else if first_port_check {
            self.enqueue_dialog(
                port_report.unwrap_or_else(|| "Port check finished.".into()),
                DialogButtons::Ok,
                Continuation::StartupContinue {
                    auto_connect: want_auto,
                },
            );
        } else if want_auto && self.dialogs.is_empty() && self.state.is_off() {
            self.begin_connect(true, now);
        }
    }

    // ------------------------------------------------------------- main input

    pub fn handle(&mut self, cmd: Command, now: Instant) {
        match cmd {
            Command::Toggle => match self.state {
                EngineState::Off => self.begin_connect(false, now),
                EngineState::On => self.begin_stop(true, now),
                EngineState::Starting => self.cancel_start(),
                _ => {}
            },
            Command::Disconnect { can_cancel } => match self.state {
                EngineState::On => self.begin_stop(can_cancel, now),
                EngineState::Starting => self.cancel_start(),
                _ => {}
            },
            Command::Quit => self.cmd_quit(now),
            Command::UiClosed => self.force_shutdown(now),
            Command::Answer { request_id, choice } => self.cmd_answer(request_id, choice, now),
            Command::SetPreset(name) => {
                if !self.state.is_off() {
                    return;
                }
                if let Some(p) = model::preset(&name) {
                    self.settings.preset = name.clone();
                    self.settings.cmd = p.cmd.to_string();
                    self.settings.proxy = p.proxy.to_string();
                    if let Some(port) = self.settings.preset_ports.get(&name).copied() {
                        let _ = set_proxy_port(&mut self.settings, port);
                    }
                    if p.proxy.is_empty() {
                        self.settings.mode = Mode::Whole;
                    }
                    self.save_settings();
                    self.emit_state();
                }
            }
            Command::SetCmd(v) => {
                if self.state.is_off() {
                    self.edit_settings(|s| s.cmd = v);
                }
            }
            Command::SetProxy(v) => {
                if self.state.is_off() {
                    self.edit_settings(|s| s.proxy = v);
                }
            }
            Command::SetMode(m) => {
                if !self.state.is_off() {
                    return;
                }
                if m == Mode::Apps && self.settings.proxy.trim().is_empty() {
                    self.notice("Tunnelling only chosen apps needs a proxy tool (like GreenTunnel). For GoodbyeDPI use 'Whole PC'.");
                    return;
                }
                self.settings.mode = m;
                self.save_settings();
                self.emit_state();
            }
            Command::SetRestartOpen(v) => self.edit_settings(|s| s.restart_open = v),
            Command::SetAutoConnect(v) => self.edit_settings(|s| s.auto_connect = v),
            Command::SetMinTray(v) => self.edit_settings(|s| s.min_tray = v),
            Command::SetExitTray(v) => self.edit_settings(|s| s.exit_tray = v),
            Command::SetAutostart(v) => match self.platform.set_autostart(v) {
                Ok(()) => self.emit_state(),
                Err(e) => {
                    self.platform
                        .app_log(&format!("Could not change startup setting: {e}"));
                    self.notice(format!(
                        "Could not change the 'Start with Windows' setting.\n\n{e}"
                    ));
                    self.emit_state();
                }
            },
            Command::AddApps(paths) => {
                if !self.state.is_off() {
                    return;
                }
                for p in paths {
                    self.add_queue.push_back(p);
                }
                self.process_add_queue();
            }
            Command::RemoveApp(path) => {
                if !self.state.is_off() {
                    return;
                }
                if let Some(idx) = self
                    .settings
                    .apps
                    .iter()
                    .position(|a| platform::same_path(&a.path, &path))
                {
                    let path = self.settings.apps[idx].path.clone();
                    if let Err(error) = self.platform.delete_shortcuts(&path) {
                        self.notice(format!(
                            "Could not clean up the desktop shortcut.\n\n{error}"
                        ));
                    }
                    self.settings.apps.remove(idx);
                    self.shortcuts.remove(&path);
                    self.save_settings();
                    self.emit_state();
                }
            }
            Command::LaunchApp(path) => self.request_launch(&path, now),
            Command::CreateShortcut(path) => self.change_shortcut(&path, true),
            Command::DeleteShortcut(path) => self.change_shortcut(&path, false),
            Command::RefreshShortcuts => {
                self.refresh_shortcuts();
                self.emit_state();
            }
            Command::RefreshRunningApps => {
                let apps = self.platform.running_apps();
                self.events.push(Event::RunningApps(apps));
            }
            Command::AppWindowShown(generation, info) => {
                self.app_window_shown(generation, info, now)
            }
            Command::InternalProbeFailed(gen) => {
                if let Some(s) = self.session.as_mut() {
                    if s.generation == gen
                        && self.state == EngineState::On
                        && s.mode == Mode::Whole
                        && s.proxy.is_some()
                        && !s.test_failed
                    {
                        s.test_failed = true;
                        self.platform
                            .app_log("Test request through the tunnel failed (tool is listening on the port).");
                        self.emit_state();
                    }
                }
            }
        }
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    pub fn should_exit(&self) -> bool {
        self.exit_requested
    }

    pub fn state(&self) -> &EngineState {
        &self.state
    }

    pub fn snapshot(&self) -> UiSnapshot {
        let on = self.session.is_some()
            && matches!(
                self.state,
                EngineState::On | EngineState::Stopping | EngineState::WaitingForUser
            );
        let (status_text, sub_text) = match self.state {
            EngineState::Off => (
                "Disconnected".to_string(),
                "Normal internet, no tunnel".to_string(),
            ),
            EngineState::Starting => (
                "Starting...".to_string(),
                "Starting the tunnel tool...".to_string(),
            ),
            EngineState::ElevationPending => (
                "Disconnected".to_string(),
                "Waiting for administrator approval...".to_string(),
            ),
            EngineState::ShuttingDown => ("Disconnected".to_string(), "Closing...".to_string()),
            EngineState::On | EngineState::Stopping | EngineState::WaitingForUser => {
                match self.session.as_ref() {
                    Some(s) => {
                        let sub = if s.mode == Mode::Apps {
                            if s.wait_note.is_empty() {
                                format!("Your chosen apps are tunnelled through {}", s.preset)
                            } else {
                                s.wait_note.clone()
                            }
                        } else if s.test_failed {
                            "On, but a test request failed".to_string()
                        } else {
                            format!("Your PC is tunnelled through {}", s.preset)
                        };
                        ("Connected".to_string(), sub)
                    }
                    None => (
                        "Disconnected".to_string(),
                        "Normal internet, no tunnel".to_string(),
                    ),
                }
            }
        };
        UiSnapshot {
            state: self.state.clone(),
            on,
            status_text,
            sub_text,
            preset: self.settings.preset.clone(),
            presets: model::preset_names(),
            cmd: self.settings.cmd.clone(),
            proxy: self.settings.proxy.clone(),
            mode: self.settings.mode.clone(),
            restart_open: self.settings.restart_open,
            auto_connect: self.settings.auto_connect,
            min_tray: self.settings.min_tray,
            exit_tray: self.settings.exit_tray,
            autostart: self.platform.autostart_enabled(),
            apps: self.settings.apps.clone(),
            shortcuts: self.shortcuts.clone(),
            version: APP_VERSION,
            elevation: self.platform.is_admin(),
        }
    }

    // ------------------------------------------------------------ periodic tick

    pub fn tick(&mut self, now: Instant) {
        match self.state {
            EngineState::Starting => self.tick_starting(now),
            EngineState::On => self.tick_on(now),
            _ => {}
        }
    }

    // ------------------------------------------------------------ connect flow

    fn capture_baseline(&self, proxy: &ProxyAddress, proxy_raw: &str) -> ProxyState {
        let cur = self.platform.read_proxy();
        let mut baseline = cur.clone();
        if cur.enabled() {
            if let Some(srv) = cur.server_text() {
                let same = srv.trim().eq_ignore_ascii_case(proxy_raw)
                    || srv.trim().eq_ignore_ascii_case(&proxy.wininet_server());
                let dead = platform::is_dead_loopback_proxy(&srv, |port| {
                    self.platform.probe_port("127.0.0.1", port, PROBE_TIMEOUT)
                });
                if same || dead {
                    // A leftover entry pointing at our own or a dead local proxy must
                    // never be treated as the user's "original" configuration.
                    baseline = ProxyState::with_values(Some(0), None);
                }
            }
        }
        baseline
    }

    fn begin_connect(&mut self, keep_open: bool, now: Instant) {
        if !self.state.is_off() {
            return;
        }
        if self.dialogs.iter().any(|d| {
            matches!(
                d.request.buttons,
                DialogButtons::PortActions | DialogButtons::PortNoSwitch
            )
        }) {
            return;
        }
        let cmd = self.settings.cmd.trim().to_string();
        let proxy_raw = self.settings.proxy.trim().to_string();
        if cmd.is_empty() && proxy_raw.is_empty() {
            self.notice("Enter a command, a proxy address, or both.");
            return;
        }
        let proxy = if proxy_raw.is_empty() {
            None
        } else {
            match ProxyAddress::parse(&proxy_raw) {
                Some(p) => Some(p),
                None => {
                    self.notice("Proxy address must end with a port, e.g. 127.0.0.1:8000");
                    return;
                }
            }
        };
        let mode = self.settings.mode.clone();
        if mode == Mode::Apps {
            let Some(p) = proxy.as_ref() else {
                self.notice("Tunnelling only chosen apps needs a proxy tool (like GreenTunnel). For GoodbyeDPI use 'Whole PC'.");
                return;
            };
            if self.settings.apps.is_empty() {
                self.notice("Add at least one app to the list first.");
                return;
            }
            if !p.apps_mode_capable() {
                self.notice("Tunnelling only chosen apps needs a local proxy address such as 127.0.0.1:8000 (localhost or 127.0.0.1).");
                return;
            }
        }
        let resolved = match backend::resolve(&cmd, proxy.as_ref(), self.platform.as_ref()) {
            Ok(r) => r,
            Err(e) => {
                self.notice(e.message().to_string());
                return;
            }
        };
        if let Some(proxy) = proxy.as_ref() {
            let status = self.platform.port_status(&proxy.host, proxy.port);
            let bundled = matches!(resolved.meta.id, "greentunnel" | "byedpi");
            let externally_managed = resolved.meta.id == "external-managed";
            let healthy = if externally_managed {
                status == PortStatus::Listening
            } else {
                status == PortStatus::Free
            };
            if !healthy {
                let replacement = if bundled {
                    self.free_candidate(resolved.meta.id, &proxy.host, proxy.port)
                } else {
                    None
                };
                let message = if bundled {
                    format!(
                        "Port {} is {}.{}",
                        proxy.port,
                        if status == PortStatus::Listening {
                            "already used by another program"
                        } else {
                            "blocked by Windows"
                        },
                        replacement.map_or_else(
                            || " No free preset port is available.".to_string(),
                            |port| format!(" Switch to port {port}?")
                        )
                    )
                } else {
                    format!(
                        "{} on proxy port {}. Start your tool first, or open Settings to change the address.",
                        if status == PortStatus::Free { "Nothing is running" } else { "The port is blocked" },
                        proxy.port,
                    )
                };
                self.enqueue_dialog(
                    message,
                    if replacement.is_some() {
                        DialogButtons::PortActions
                    } else {
                        DialogButtons::PortNoSwitch
                    },
                    Continuation::PortConflict {
                        port: proxy.port,
                        replacement,
                        keep_open,
                    },
                );
                return;
            }
        }
        let needs_admin = self.settings.admin_required() || resolved.meta.id == "goodbyedpi";
        if needs_admin && self.pending_launch.is_some() {
            self.notice("This tunnel tool needs administrator rights. It cannot be started from an app shortcut.");
            return;
        }
        // Persist validated settings before elevation or any networking change.
        self.save_settings();
        if needs_admin && !self.platform.is_admin() {
            self.state = EngineState::ElevationPending;
            self.emit_state();
            match self.platform.elevate(true) {
                Ok(()) => {
                    // The elevated copy takes over; this instance exits without
                    // touching networking.
                    self.state = EngineState::ShuttingDown;
                    self.events.push(Event::Exit);
                    self.exit_requested = true;
                }
                Err(_) => {
                    self.state = EngineState::Off;
                    self.emit_state();
                    self.notice(
                        "This tool needs administrator rights, and the request was cancelled.",
                    );
                }
            }
            return;
        }
        let baseline = proxy.as_ref().map(|p| self.capture_baseline(p, &proxy_raw));
        let log_path = self.platform.data_file("tool.log");
        let cwd = log_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| self.platform.data_file(""));
        let _ = std::fs::create_dir_all(&cwd);
        let mut fail_tail = String::new();
        let started: Result<ActiveBackend, String> = match &resolved.plan {
            BackendPlan::NativeGt(cfg) => {
                let log = SharedLog::new();
                match GtServer::start(cfg.clone(), log.clone()) {
                    Ok(server) => Ok(ActiveBackend::NativeGt { server, log }),
                    Err(e) => {
                        fail_tail = log.tail(6);
                        Err(e)
                    }
                }
            }
            BackendPlan::Process { program, args } => {
                let spec = SpawnSpec {
                    program,
                    args,
                    log_path: &log_path,
                    cwd: &cwd,
                };
                match self.platform.spawn(&spec) {
                    Ok(handle) => Ok(ActiveBackend::Process { handle }),
                    Err(e) => {
                        fail_tail = self.platform.read_log_tail(&log_path, 6);
                        Err(e)
                    }
                }
            }
            BackendPlan::ExternalPort { .. } => Ok(ActiveBackend::External),
        };
        let backend = match started {
            Ok(b) => b,
            Err(e) => {
                self.state = EngineState::Off;
                let mut msg = format!("Could not start: {cmd}\n{e}");
                if !fail_tail.is_empty() {
                    msg.push_str("\n\nWhat the tool said:\n");
                    msg.push_str(&fail_tail);
                }
                self.emit_state();
                self.notice(msg);
                return;
            }
        };
        self.generation += 1;
        let ready_port = proxy.as_ref().map(|p| p.port);
        let probe_host = proxy
            .as_ref()
            .map(|p| p.host.clone())
            .unwrap_or_else(|| "127.0.0.1".to_string());
        self.pending = Some(PendingStart {
            generation: self.generation,
            started: now,
            keep_open,
            mode,
            preset: self.settings.preset.clone(),
            cmd,
            proxy_raw,
            proxy,
            meta: resolved.meta,
            backend: Some(backend),
            log_path,
            baseline,
            ready_port,
            probe_host,
            last_probe: None,
            exited_at: None,
        });
        self.state = EngineState::Starting;
        self.emit_state();
    }

    fn tick_starting(&mut self, now: Instant) {
        let Some(p) = self.pending.as_ref() else {
            return;
        };
        let elapsed = now.saturating_duration_since(p.started);
        let alive = p.backend.as_ref().and_then(|b| b.process_alive());
        let port = p.ready_port;
        let host = p.probe_host.clone();
        let tool_id = p.meta.id;
        let exited_at = p.exited_at;
        let last_probe = p.last_probe;
        let not_started_msg = || {
            match port {
            Some(port) => format!(
                "The tunnel tool did not start, so nothing is listening on port {port}.\n\nCheck that it is installed and that the command and proxy address are right."
            ),
            None => "The tunnel tool did not start.\n\nCheck the command and that it is installed.".to_string(),
        }
        };

        // Give a just-exited process a short grace period in case the tool
        // handed its listening socket to a child before exiting.
        if let (Some(port), Some(exited)) = (port, exited_at) {
            if now.saturating_duration_since(exited) >= EARLY_EXIT_GRACE {
                if self.platform.probe_port(&host, port, PROBE_TIMEOUT) {
                    self.finalize_on(now);
                } else {
                    self.fail_start(Some(not_started_msg()));
                }
                return;
            }
        }
        if elapsed >= READY_TIMEOUT {
            self.fail_start(Some(not_started_msg()));
            return;
        }
        match port {
            Some(port) => {
                if alive == Some(false) {
                    if let Some(p) = self.pending.as_mut() {
                        p.exited_at.get_or_insert(now);
                        p.last_probe = Some(now);
                    }
                    if self.platform.probe_port(&host, port, PROBE_TIMEOUT) {
                        self.finalize_on(now);
                    }
                    return;
                }
                let probe_due = last_probe
                    .map(|t| now.saturating_duration_since(t) >= PROBE_INTERVAL)
                    .unwrap_or(true);
                if probe_due {
                    if let Some(p) = self.pending.as_mut() {
                        p.last_probe = Some(now);
                    }
                    if self.platform.probe_port(&host, port, PROBE_TIMEOUT) {
                        self.finalize_on(now);
                    }
                }
            }
            None => {
                if alive == Some(false) {
                    let msg = if tool_id == "goodbyedpi" {
                        backend::GOODBYE_HINT.to_string()
                    } else {
                        "The tool stopped right after starting.\n\nCheck the command (use the full path if it is not in PATH) and that it is allowed to run.".to_string()
                    };
                    self.fail_start(Some(msg));
                } else if alive.is_none() || elapsed >= PACKET_LIVENESS {
                    self.finalize_on(now);
                }
            }
        }
    }

    fn fail_start(&mut self, msg: Option<String>) {
        let Some(mut p) = self.pending.take() else {
            return;
        };
        let port_conflict = p.proxy.as_ref().and_then(|proxy| {
            let status = self.platform.port_status(&proxy.host, proxy.port);
            let bundled = matches!(p.meta.id, "greentunnel" | "byedpi");
            ((bundled && status != PortStatus::Free)
                || (p.meta.id == "external-managed" && status != PortStatus::Listening))
                .then_some((p.meta.id, proxy.host.clone(), proxy.port, status, bundled))
        });
        let tail = pending_tail(self.platform.as_ref(), &p);
        if let Some(b) = p.backend.take() {
            b.stop();
        }
        // The WinINet proxy is only changed in finalize_on(), after readiness,
        // so a startup failure here leaves networking exactly as it was.
        self.state = EngineState::Off;
        if let Some((tool, host, port, status, bundled)) = port_conflict {
            let replacement = bundled
                .then(|| self.free_candidate(tool, &host, port))
                .flatten();
            self.emit_state();
            self.show_port_conflict(port, replacement, p.keep_open, status);
            return;
        }
        self.pending_launch = None;
        let mut text = msg.unwrap_or_else(|| format!("Could not start: {}", p.cmd));
        if !tail.is_empty() {
            text.push_str("\n\nWhat the tool said:\n");
            text.push_str(&tail);
        }
        self.emit_state();
        self.notice(text);
    }

    fn finalize_on(&mut self, now: Instant) {
        let Some(mut p) = self.pending.take() else {
            return;
        };
        let mut applied = false;
        if p.mode == Mode::Whole {
            if let Some(proxy) = &p.proxy {
                let active = ProxyState::active_proxy(&proxy.wininet_server());
                // Take the baseline at the point of mutation, not before the
                // readiness wait, which can last long enough for a user edit.
                p.baseline = Some(self.capture_baseline(proxy, &p.proxy_raw));
                let journal = Journal {
                    version: 1,
                    target: proxy.wininet_server(),
                    baseline: p.baseline.clone().unwrap_or_default(),
                };
                if let Err(e) = self.write_journal(&journal) {
                    self.pending = Some(p);
                    self.fail_start(Some(format!(
                        "Cannot save the proxy recovery journal. Windows proxy settings were not changed.\n\n{e}"
                    )));
                    return;
                }
                match self.platform.apply_proxy(&active) {
                    Ok(()) => {
                        applied = true;
                    }
                    Err(e) => {
                        let recovery = match self.platform.apply_proxy(&journal.baseline) {
                            Ok(()) => {
                                self.remove_journal();
                                "Your previous Windows proxy settings were restored.".to_string()
                            }
                            Err(e) => format!(
                                "Windows proxy restoration failed: {e}\nCheck Windows Settings > Network & Internet > Proxy. The recovery journal was retained."
                            ),
                        };
                        if let Some(b) = p.backend.take() {
                            b.stop();
                        }
                        self.state = EngineState::Off;
                        self.pending_launch = None;
                        self.emit_state();
                        self.notice(format!(
                            "Network Tunnel could not change the Windows proxy settings, so the tunnel was not started.\n\n{e}\n\n{recovery}"
                        ));
                        return;
                    }
                }
            }
        }

        let mut proxy_flag = String::new();
        let mut ignored: BTreeMap<u32, String> = BTreeMap::new();
        let mut seen: HashSet<ProcessIdentity> = HashSet::new();
        if p.mode == Mode::Apps {
            proxy_flag = p
                .proxy
                .as_ref()
                .map(|x| x.chromium_flag())
                .unwrap_or_default();
            let first_scan = self.collect_app_processes();
            for (app, info) in &first_scan {
                if !is_main_process(&info.command_line) {
                    continue;
                }
                if has_any_proxy_arg(&info.command_line) {
                    continue;
                }
                if self.settings.restart_open && !p.keep_open {
                    match self.relaunch_add_proxy(info, app, &proxy_flag, false) {
                        // Count a just-relaunched process as seen immediately:
                        // it may not show up in the scan below yet.
                        Ok(identity) => {
                            if let Some(id) = identity {
                                seen.insert(id);
                            }
                        }
                        Err(e) => {
                            let msg = format!(
                                "Network Tunnel could not restart {} to tunnel it.\n\n{}",
                                app.label, e
                            );
                            self.platform.app_log(&msg);
                            self.notice(msg);
                            ignored.insert(info.pid, app.label.clone());
                        }
                    }
                } else {
                    ignored.insert(info.pid, app.label.clone());
                }
            }
            for (_, info) in self.collect_app_processes() {
                seen.insert(info.identity());
            }
        }
        let wait_note = compute_wait_note(&ignored);
        let window_watch = if p.mode == Mode::Apps {
            let paths = self
                .settings
                .apps
                .iter()
                .map(|app| app.path.clone())
                .collect();
            let tx = self.self_tx.clone();
            let generation = p.generation;
            self.platform.watch_app_windows(
                paths,
                Box::new(move |info| {
                    let _ = tx.send(Command::AppWindowShown(generation, info));
                }),
            )
        } else {
            None
        };
        let backend = p.backend.take();
        let session = Session {
            generation: p.generation,
            mode: p.mode.clone(),
            preset: p.preset.clone(),
            tool_id: p.meta.id,
            keep_open: p.keep_open,
            proxy_raw: p.proxy_raw.clone(),
            proxy: p.proxy.clone(),
            backend,
            log_path: p.log_path.clone(),
            baseline: p.baseline.clone(),
            applied_proxy: applied,
            proxy_flag,
            last_health: Some(now),
            misses: 0,
            test_failed: false,
            seen,
            ignored,
            restarts: Vec::new(),
            pending_new: BTreeMap::new(),
            last_app_scan: Some(now),
            watcher_paused: false,
            window_watch,
            wait_note,
        };
        let probe = if p.mode == Mode::Whole {
            p.proxy.as_ref().and_then(|proxy| {
                let scheme = proxy.scheme.as_deref().unwrap_or("http");
                if matches!(scheme, "socks" | "socks5" | "socks4") {
                    None
                } else {
                    Some((proxy.host.clone(), proxy.port, p.generation))
                }
            })
        } else {
            None
        };
        self.session = Some(session);
        self.state = EngineState::On;
        self.save_settings();
        self.emit_state();
        if let Some((host, port, generation)) = probe {
            let platform = self.platform.clone();
            let tx = self.self_tx.clone();
            let _ = std::thread::Builder::new()
                .name("probe".into())
                .spawn(move || {
                    if platform.http_probe(&host, port, PROBE_TEST_TIMEOUT) == Some(false) {
                        let _ = tx.send(Command::InternalProbeFailed(generation));
                    }
                });
        }
        if let Some(path) = self.pending_launch.take() {
            if let Some(app) = self.listed_app(&path) {
                self.launch_from_shortcut(app, None);
            }
        }
    }

    fn cancel_start(&mut self) {
        if self.state != EngineState::Starting {
            return;
        }
        self.pending_launch = None;
        if let Some(mut p) = self.pending.take() {
            if let Some(b) = p.backend.take() {
                b.stop();
            }
        }
        self.state = EngineState::Off;
        self.emit_state();
        if self.quit_requested {
            self.add_queue.clear();
            self.dialogs.clear();
            self.shutdown();
        }
    }

    // ----------------------------------------------------------- disconnect flow

    fn disconnect_targets(&self) -> Vec<StopTarget> {
        let Some(s) = self.session.as_ref() else {
            return Vec::new();
        };
        if s.proxy_flag.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (app, info) in self.collect_app_processes() {
            if !is_main_process(&info.command_line) {
                continue;
            }
            if has_exact_flag(&info.command_line, &s.proxy_flag) {
                out.push(StopTarget {
                    identity: Some(info.identity()),
                    pid: info.pid,
                    exe_name: Path::new(&app.path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    app_path: app.path.clone(),
                    label: app.label.clone(),
                });
            }
        }
        out
    }

    fn begin_stop(&mut self, can_cancel: bool, now: Instant) {
        self.pending_launch = None;
        if self.state != EngineState::On || self.session.is_none() {
            return;
        }
        self.state = EngineState::Stopping;
        if self
            .session
            .as_ref()
            .map(|s| s.mode == Mode::Apps)
            .unwrap_or(false)
        {
            let targets = self.disconnect_targets();
            if !targets.is_empty() {
                let mut names: Vec<String> = Vec::new();
                for t in &targets {
                    let name = strip_label_suffix(&t.label);
                    if !name.is_empty() && !names.contains(&name) {
                        names.push(name);
                    }
                }
                let mut msg = format!(
                    "{} is open through the tunnel. Restart it so it goes back to normal internet?\n\nYes: restart it now\nNo: leave it open (it has no internet until you close and reopen it)",
                    names.join(", ")
                );
                let buttons = if can_cancel {
                    msg.push_str("\nCancel: go back and stay connected");
                    DialogButtons::YesNoCancel
                } else {
                    DialogButtons::YesNo
                };
                self.state = EngineState::WaitingForUser;
                self.enqueue_dialog(
                    msg,
                    buttons,
                    Continuation::Disconnect {
                        can_cancel,
                        targets,
                    },
                );
                self.emit_state();
                return;
            }
        }
        self.finish_disconnect(false, Vec::new(), now);
    }

    fn finish_disconnect(&mut self, restart_apps: bool, targets: Vec<StopTarget>, now: Instant) {
        let Some(mut session) = self.session.take() else {
            self.state = EngineState::Off;
            self.after_dialog_idle(now);
            return;
        };
        let mut restore_err: Option<String> = None;
        if session.mode == Mode::Apps {
            if restart_apps {
                for t in &targets {
                    let found = self
                        .platform
                        .app_processes(&[&t.exe_name])
                        .into_iter()
                        .find(|p| match t.identity {
                            // A PID can be reused while the confirmation dialog
                            // was open; creation time proves it is still the same
                            // process we offered to restart.
                            Some(owned) => p.identity() == owned,
                            None => p.pid == t.pid,
                        } && platform::same_path(&p.exe_path, &t.app_path));
                    if let Some(info) = found {
                        let aumid = self
                            .settings
                            .apps
                            .iter()
                            .find(|a| platform::same_path(&a.path, &t.app_path))
                            .and_then(|a| a.aumid.clone());
                        if let Err(e) = self.relaunch_remove_proxy(
                            &info,
                            &t.app_path,
                            aumid.as_deref(),
                            &session.proxy_flag,
                        ) {
                            self.platform
                                .app_log(&format!("Could not restart {}: {e}", t.label));
                        }
                    }
                }
            }
            // Selected-apps mode must never leave a WinINet change made by the
            // tool behind, but must not overwrite unrelated user changes either.
            if let Some(baseline) = &session.baseline {
                let cur = self.platform.read_proxy();
                if cur.enabled() {
                    if let Some(srv) = cur.server_text() {
                        let addr = platform::proxy_addr(&session.proxy_raw);
                        if !addr.is_empty() && srv.contains(&addr) && &cur != baseline {
                            if let Err(e) = self.platform.apply_proxy(baseline) {
                                restore_err = Some(e);
                            }
                        }
                    }
                }
            }
        } else {
            restore_err = self.restore_owned_proxy(&session).err();
        }
        if let Some(error) = &restore_err {
            self.platform.app_log(&format!(
                "Could not restore WinINet proxy settings: {error}",
            ));
        }
        if let Some(b) = session.backend.take() {
            b.stop();
        }
        self.state = EngineState::Off;
        self.emit_state();
        if let Some(e) = restore_err {
            self.notice(format!(
                "Network Tunnel could not restore your Windows proxy settings automatically.\n\n{e}\n\nOpen Settings > Network & Internet > Proxy to check your proxy."
            ));
        }
        if let Some(msg) = self.after_disconnect_notice.take() {
            self.notice(msg);
        }
        if let Some((tool, host, port, keep_open)) = self.after_disconnect_port.take() {
            let status = self.platform.port_status(&host, port);
            let bundled = matches!(tool, "greentunnel" | "byedpi");
            let needs_prompt = if bundled {
                status == PortStatus::Listening || status == PortStatus::Blocked
            } else {
                tool == "external-managed" && status != PortStatus::Listening
            };
            if needs_prompt {
                let replacement = bundled
                    .then(|| self.free_candidate(tool, &host, port))
                    .flatten();
                self.show_port_conflict(port, replacement, keep_open, status);
            }
        }
        self.after_dialog_idle(now);
    }

    // ------------------------------------------------------------- health/timers

    fn next_tick_delay(&self, now: Instant) -> Duration {
        match self.state {
            EngineState::Starting | EngineState::Stopping => Duration::from_millis(50),
            EngineState::On => {
                let Some(session) = &self.session else {
                    return HEALTH_INTERVAL;
                };
                let health = session
                    .last_health
                    .map_or(now, |last| last + HEALTH_INTERVAL);
                let next = session.app_watch_interval().map_or(health, |interval| {
                    health.min(session.last_app_scan.map_or(now, |last| last + interval))
                });
                next.saturating_duration_since(now)
            }
            _ => Duration::from_millis(120),
        }
    }

    fn tick_on(&mut self, now: Instant) {
        let health_due = self
            .session
            .as_ref()
            .map(|s| {
                s.last_health
                    .map(|t| now.saturating_duration_since(t) >= HEALTH_INTERVAL)
                    .unwrap_or(true)
            })
            .unwrap_or(false);
        if health_due {
            self.health_check(now);
        }
        if self.state != EngineState::On {
            return;
        }
        let apps_due = self
            .session
            .as_ref()
            .and_then(|s| {
                s.app_watch_interval().map(|interval| {
                    s.last_app_scan
                        .map(|t| now.saturating_duration_since(t) >= interval)
                        .unwrap_or(true)
                })
            })
            .unwrap_or(false);
        if apps_due {
            self.watch_apps(now);
        }
    }

    fn undo_tool_system_proxy(&mut self) {
        let Some(s) = self.session.as_ref() else {
            return;
        };
        if s.mode != Mode::Apps {
            return;
        }
        let (Some(baseline), Some(proxy)) = (s.baseline.clone(), s.proxy.as_ref()) else {
            return;
        };
        let addr = platform::proxy_addr(&s.proxy_raw);
        if addr.is_empty() || proxy.port == 0 {
            return;
        }
        let cur = self.platform.read_proxy();
        if cur.enabled() {
            if let Some(srv) = cur.server_text() {
                if srv.contains(&addr) && cur != baseline {
                    match self.platform.apply_proxy(&baseline) {
                        Ok(()) => self
                            .platform
                            .app_log("Undid a Windows proxy change made by the tunnel tool in selected-apps mode."),
                        Err(e) => self
                            .platform
                            .app_log(&format!("Could not undo a Windows proxy change made by the tool: {e}")),
                    }
                }
            }
        }
    }

    fn health_check(&mut self, now: Instant) {
        self.undo_tool_system_proxy();
        let checked_dead = {
            let Some(s) = self.session.as_ref() else {
                return;
            };
            if let Some(proxy) = s.proxy.as_ref() {
                (
                    true,
                    !self
                        .platform
                        .probe_port(&proxy.host, proxy.port, PROBE_TIMEOUT),
                )
            } else if let Some(alive) = s.backend.as_ref().and_then(|b| b.process_alive()) {
                (true, !alive)
            } else {
                (false, false)
            }
        };
        let stop_now = {
            let Some(s) = self.session.as_mut() else {
                return;
            };
            s.last_health = Some(now);
            if !checked_dead.0 {
                false
            } else if !checked_dead.1 {
                s.misses = 0;
                false
            } else {
                s.misses += 1;
                s.misses >= 3
            }
        };
        if !stop_now {
            return;
        }
        self.platform
            .app_log("The tunnel tool stopped responding; turning the tunnel off.");
        if let Some(session) = self.session.as_ref() {
            if let Some(proxy) = session.proxy.as_ref() {
                self.after_disconnect_port = Some((
                    session.tool_id,
                    proxy.host.clone(),
                    proxy.port,
                    session.keep_open,
                ));
            }
        }
        let tail = self
            .session
            .as_ref()
            .map(|s| session_tail(self.platform.as_ref(), s, 6))
            .unwrap_or_default();
        self.events
            .push(Event::BackendStopped { tail: tail.clone() });
        let mut msg = "The tunnel tool stopped, so the tunnel was turned off.".to_string();
        if !tail.is_empty() {
            msg.push_str("\n\nWhat the tool said:\n");
            msg.push_str(&tail);
        }
        self.after_disconnect_notice = Some(msg);
        self.begin_stop(false, now);
    }

    fn watch_apps(&mut self, now: Instant) {
        let Some(s) = self.session.as_ref() else {
            return;
        };
        if s.proxy_flag.is_empty() {
            return;
        }
        let procs = self.collect_app_processes();
        let current: HashSet<u32> = procs.iter().map(|(_, i)| i.pid).collect();
        let mut wait_note_changed = false;
        {
            let Some(s) = self.session.as_mut() else {
                return;
            };
            s.last_app_scan = Some(now);
            s.seen.retain(|id| current.contains(&id.pid));
            s.pending_new.retain(|p, _| current.contains(p));
            s.ignored.retain(|p, _| current.contains(p));
            for (_, info) in &procs {
                if s.seen.insert(info.identity()) && is_new_untunneled_app(s, info) {
                    s.pending_new.entry(info.pid).or_insert(now);
                }
            }
            let note = compute_wait_note(&s.ignored);
            if note != s.wait_note {
                s.wait_note = note;
                wait_note_changed = true;
            }
        }
        if wait_note_changed {
            self.emit_state();
        }
        // Coalescing: only restart processes that stayed in the same state for a moment.
        let due: Vec<(AppEntry, ProcessInfo)> = {
            let Some(s) = self.session.as_ref() else {
                return;
            };
            let pids: Vec<u32> = s
                .pending_new
                .iter()
                .filter(|(_, t)| now.saturating_duration_since(**t) >= APP_RESTART_DELAY)
                .map(|(p, _)| *p)
                .collect();
            pids.iter()
                .filter_map(|pid| procs.iter().find(|(_, i)| i.pid == *pid).cloned())
                .collect()
        };
        for (app, info) in due {
            if !self.restart_new_app(&app, &info, now) {
                break;
            }
        }
    }

    fn app_window_shown(&mut self, generation: u64, info: ProcessInfo, now: Instant) {
        if self.state != EngineState::On {
            return;
        }
        let Some(session) = self
            .session
            .as_mut()
            .filter(|s| s.generation == generation && s.mode == Mode::Apps && !s.watcher_paused)
        else {
            return;
        };
        if !is_new_untunneled_app(session, &info) {
            return;
        }
        let Some(app) = self
            .settings
            .apps
            .iter()
            .find(|app| platform::same_path(&app.path, &info.exe_path))
            .cloned()
        else {
            return;
        };
        if session.seen.insert(info.identity()) || session.pending_new.contains_key(&info.pid) {
            self.restart_new_app(&app, &info, now);
        }
    }

    fn restart_new_app(&mut self, app: &AppEntry, info: &ProcessInfo, now: Instant) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        session.pending_new.remove(&info.pid);
        session
            .restarts
            .retain(|t| now.saturating_duration_since(*t) <= RESTART_WINDOW);
        if session.restarts.len() >= RESTART_LIMIT {
            session.watcher_paused = true;
            session.window_watch = None;
            self.platform
                .app_log("Automatic app tunnelling paused after repeated restarts.");
            self.notice("An app keeps restarting without the tunnel setting, so automatic tunnelling was paused.\n\nIt probably does not support it. Remove it from the list.");
            return false;
        }
        session.restarts.push(now);
        let flag = session.proxy_flag.clone();
        match self.relaunch_add_proxy(info, app, &flag, true) {
            Ok(identity) => {
                if let Some(id) = identity {
                    if let Some(session) = self.session.as_mut() {
                        session.seen.insert(id);
                    }
                }
            }
            Err(error) => {
                let message = format!(
                    "Network Tunnel could not restart {} to tunnel it.\n\n{}",
                    app.label, error
                );
                self.platform.app_log(&message);
                self.notice(message);
            }
        }
        true
    }

    // ------------------------------------------------------- application helpers

    fn collect_app_processes(&self) -> Vec<(AppEntry, ProcessInfo)> {
        let apps = &self.settings.apps;
        let candidates: Vec<_> = apps
            .iter()
            .filter_map(|app| Some((Path::new(&app.path).file_name()?.to_str()?, app)))
            .collect();
        let names: Vec<_> = candidates.iter().map(|(name, _)| *name).collect();
        self.platform
            .app_processes(&names)
            .into_iter()
            .filter_map(|info| {
                let image_name = Path::new(&info.exe_path).file_name()?.to_str()?;
                let (_, app) = candidates.iter().find(|(name, app)| {
                    name.eq_ignore_ascii_case(image_name)
                        && platform::same_path(&info.exe_path, &app.path)
                })?;
                Some(((*app).clone(), info))
            })
            .collect()
    }

    fn relaunch_add_proxy(
        &self,
        info: &ProcessInfo,
        app: &AppEntry,
        flag: &str,
        quiet: bool,
    ) -> Result<Option<ProcessIdentity>, String> {
        let mut args = cmdline::command_line_args(&info.command_line, Some(&info.exe_path));
        args = cmdline::strip_proxy_server_args(&args);
        if !flag.is_empty() {
            args.push(flag.to_string());
        }
        self.restart_app(info, app, &args, quiet)
    }

    fn restart_app(
        &self,
        info: &ProcessInfo,
        app: &AppEntry,
        args: &[String],
        quiet: bool,
    ) -> Result<Option<ProcessIdentity>, String> {
        if !self.platform.close_app_process(info.identity(), quiet)? {
            return Ok(None);
        }
        self.platform
            .start_app(&app.path, args, app.aumid.as_deref())
    }

    fn relaunch_remove_proxy(
        &self,
        info: &ProcessInfo,
        app_path: &str,
        aumid: Option<&str>,
        flag: &str,
    ) -> Result<Option<ProcessIdentity>, String> {
        let mut args = cmdline::command_line_args(&info.command_line, Some(&info.exe_path));
        // Remove only the exact proxy argument Network Tunnel added.
        args.retain(|a| a != flag);
        if !self.platform.close_app_process(info.identity(), false)? {
            return Ok(None);
        }
        self.platform.start_app(app_path, &args, aumid)
    }

    fn process_add_queue(&mut self) {
        loop {
            if !self.dialogs.is_empty() {
                break;
            }
            let Some(path) = self.add_queue.pop_front() else {
                break;
            };
            self.add_app_step(&path);
        }
    }

    fn add_app_step(&mut self, raw_path: &str) {
        let trimmed = raw_path.trim().trim_matches('"');
        if trimmed.is_empty() {
            return;
        }
        let is_exe = Path::new(trimmed)
            .extension()
            .map(|e| e.eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        if !is_exe {
            self.notice("Only .exe programs can be added.");
            return;
        }
        if !Path::new(trimmed).is_file() {
            self.notice(format!("That file was not found:\n{trimmed}"));
            return;
        }
        let canon = display_canonical(trimmed);
        if self
            .settings
            .apps
            .iter()
            .any(|a| platform::same_path(&a.path, &canon))
        {
            return;
        }
        let label = self
            .platform
            .file_description(&canon)
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| {
                Path::new(&canon)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        if !self.platform.is_chromium_app(&canon) {
            self.enqueue_dialog(
                "This does not look like a Chrome/Edge/Electron-based app, so it probably can't be tunnelled on its own (it may even fail to open).\n\nAdd it anyway?",
                DialogButtons::YesNo,
                Continuation::AddConfirm {
                    path: canon,
                    label,
                },
            );
            return;
        }
        self.finalize_add_app(&canon, &label);
    }

    fn finalize_add_app(&mut self, path: &str, label: &str) {
        let name = Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let aumid = if path.to_ascii_lowercase().contains("\\windowsapps\\") {
            self.platform.packaged_aumid(path)
        } else {
            None
        };
        let entry = AppEntry {
            name,
            path: path.to_string(),
            label: label.to_string(),
            aumid,
        };
        if self.settings.add_app(entry) {
            self.refresh_shortcuts();
            self.save_settings();
            self.emit_state();
        }
    }

    // --------------------------------------------------------------- dialog/quit

    fn enqueue_dialog(
        &mut self,
        message: impl Into<String>,
        buttons: DialogButtons,
        continuation: Continuation,
    ) {
        let id = self.next_dialog_id;
        self.next_dialog_id += 1;
        self.dialogs.push_back(ActiveDialog {
            request: DialogRequest {
                id,
                message: message.into(),
                buttons,
            },
            continuation,
        });
        self.pump_dialog_events();
    }

    fn notice(&mut self, message: impl Into<String>) {
        self.enqueue_dialog(message, DialogButtons::Ok, Continuation::None);
    }

    fn pump_dialog_events(&mut self) {
        let front = self.dialogs.front().map(|d| d.request.id);
        if self.shown_dialog_id == front {
            return;
        }
        self.shown_dialog_id = front;
        if let Some(d) = self.dialogs.front() {
            let req = d.request.clone();
            self.events.push(Event::Dialog(req));
        }
    }

    fn cmd_answer(&mut self, request_id: u64, choice: DialogChoice, now: Instant) {
        match self.dialogs.front() {
            Some(d) if d.request.id == request_id => {}
            _ => return,
        }
        let Some(active) = self.dialogs.pop_front() else {
            return;
        };
        self.shown_dialog_id = None;
        self.events.push(Event::DialogClosed(active.request.id));
        match active.continuation {
            Continuation::None => {
                self.pump_dialog_events();
                self.after_dialog_idle(now);
            }
            Continuation::AddConfirm { path, label } => {
                if choice == DialogChoice::Yes {
                    self.finalize_add_app(&path, &label);
                }
                self.pump_dialog_events();
                self.after_dialog_idle(now);
            }
            Continuation::ShortcutRestart {
                generation,
                app,
                identity,
            } => {
                if choice == DialogChoice::Yes {
                    self.launch_from_shortcut(app, Some((generation, identity)));
                }
                self.pump_dialog_events();
                self.after_dialog_idle(now);
            }
            Continuation::Disconnect {
                can_cancel,
                targets,
            } => {
                if choice == DialogChoice::Cancel && can_cancel {
                    self.quit_requested = false;
                    if self.session.is_some() {
                        self.state = EngineState::On;
                    } else {
                        self.state = EngineState::Off;
                    }
                    self.pump_dialog_events();
                    self.emit_state();
                    self.after_dialog_idle(now);
                } else {
                    self.pump_dialog_events();
                    self.finish_disconnect(choice == DialogChoice::Yes, targets, now);
                }
            }
            Continuation::StartupContinue { auto_connect } => {
                self.pump_dialog_events();
                if auto_connect && self.state.is_off() {
                    self.begin_connect(true, now);
                }
                self.after_dialog_idle(now);
            }
            Continuation::PortConflict {
                port,
                replacement,
                keep_open,
            } => {
                match choice {
                    DialogChoice::Yes => {
                        if let Some(next) = replacement {
                            let Some(address) = ProxyAddress::parse(&self.settings.proxy) else {
                                self.pending_launch = None;
                                self.pump_dialog_events();
                                self.after_dialog_idle(now);
                                return;
                            };
                            if self.platform.port_status(&address.host, next) == PortStatus::Free {
                                if set_proxy_port(&mut self.settings, next) {
                                    self.settings
                                        .preset_ports
                                        .insert(self.settings.preset.clone(), next);
                                    self.save_settings();
                                    self.emit_state();
                                    self.pump_dialog_events();
                                    self.begin_connect(keep_open, now);
                                }
                            } else {
                                let tool = if self.settings.preset.starts_with("GreenTunnel") {
                                    "greentunnel"
                                } else {
                                    "byedpi"
                                };
                                let next_free = self.free_candidate(tool, &address.host, port);
                                self.enqueue_dialog(
                                    format!(
                                        "Port {next} was taken while the prompt was open.{}",
                                        next_free.map_or_else(
                                            || " No free preset port is available.".to_string(),
                                            |p| format!(" Try port {p}?")
                                        )
                                    ),
                                    if next_free.is_some() {
                                        DialogButtons::PortActions
                                    } else {
                                        DialogButtons::PortNoSwitch
                                    },
                                    Continuation::PortConflict {
                                        port,
                                        replacement: next_free,
                                        keep_open,
                                    },
                                );
                                self.pump_dialog_events();
                            }
                        } else {
                            self.pending_launch = None;
                        }
                    }
                    DialogChoice::No => {
                        self.pending_launch = None;
                        self.events.push(Event::OpenSettings);
                    }
                    DialogChoice::Cancel | DialogChoice::Ok => {
                        self.pending_launch = None;
                    }
                }
                self.pump_dialog_events();
                self.after_dialog_idle(now);
            }
        }
    }

    fn after_dialog_idle(&mut self, _now: Instant) {
        if !self.dialogs.is_empty() {
            return;
        }
        if self.state.is_off() && !self.add_queue.is_empty() {
            self.process_add_queue();
        }
        if self.quit_requested && self.state.is_off() && self.dialogs.is_empty() {
            self.add_queue.clear();
            self.shutdown();
        }
    }

    fn cmd_quit(&mut self, now: Instant) {
        self.quit_requested = true;
        match self.state {
            EngineState::Off => {
                let plain_only = self
                    .dialogs
                    .iter()
                    .all(|d| matches!(d.continuation, Continuation::None));
                if plain_only {
                    while let Some(d) = self.dialogs.pop_front() {
                        self.shown_dialog_id = None;
                        self.events.push(Event::DialogClosed(d.request.id));
                    }
                    self.add_queue.clear();
                    self.shutdown();
                }
            }
            EngineState::On => self.begin_stop(true, now),
            EngineState::Starting => self.cancel_start(),
            EngineState::Stopping | EngineState::WaitingForUser => {
                // If no dialog/cleanup is in flight (e.g. a non-dialog state that
                // should not persist), exit once the session is gone.
                if self.session.is_none() && self.dialogs.is_empty() {
                    self.shutdown();
                }
            }
            EngineState::ElevationPending | EngineState::ShuttingDown => {}
        }
    }

    /// GUI-gone / panic-safe cleanup: restores the proxy snapshot and stops owned
    /// processes without waiting for any dialog answer.
    pub fn force_shutdown(&mut self, now: Instant) {
        self.dialogs.clear();
        self.shown_dialog_id = None;
        self.add_queue.clear();
        self.quit_requested = true;
        if let Some(mut s) = self.session.take() {
            let _ = self.restore_owned_proxy(&s);
            if let Some(b) = s.backend.take() {
                b.stop();
            }
        }
        if let Some(mut p) = self.pending.take() {
            if let Some(b) = p.backend.take() {
                b.stop();
            }
        }
        let _ = now;
        self.state = EngineState::ShuttingDown;
        self.emit_state();
        self.events.push(Event::Exit);
        self.exit_requested = true;
    }

    fn shutdown(&mut self) {
        if self.state == EngineState::ShuttingDown {
            return;
        }
        if let Some(mut s) = self.session.take() {
            if let Some(b) = s.backend.take() {
                b.stop();
            }
        }
        if let Some(mut p) = self.pending.take() {
            if let Some(b) = p.backend.take() {
                b.stop();
            }
        }
        self.state = EngineState::ShuttingDown;
        self.emit_state();
        self.events.push(Event::Exit);
        self.exit_requested = true;
    }

    // ------------------------------------------------------------- persistence

    fn edit_settings(&mut self, f: impl FnOnce(&mut Settings)) {
        f(&mut self.settings);
        self.save_settings();
        self.emit_state();
    }

    fn save_settings(&mut self) {
        if let Err(e) = settings::save_to(&self.settings_path, &self.settings) {
            self.platform
                .app_log(&format!("Could not save settings: {e}"));
        }
    }

    fn write_journal(&self, journal: &Journal) -> Result<(), String> {
        use std::io::Write;
        let path = self.platform.data_file("session.json");
        let dir = path.parent().ok_or("Missing settings directory")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut file, journal).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        file.persist_noclobber(path).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn remove_journal(&self) {
        let _ = std::fs::remove_file(self.platform.data_file("session.json"));
    }

    fn restore_owned_proxy(&self, session: &Session) -> Result<(), String> {
        if session.applied_proxy {
            if let (Some(baseline), Some(proxy)) = (&session.baseline, &session.proxy) {
                let active = ProxyState::active_proxy(&proxy.wininet_server());
                if self.platform.read_proxy() == active {
                    self.platform.apply_proxy(baseline)?;
                }
                self.remove_journal();
            }
        }
        Ok(())
    }

    fn recover_session_journal(&mut self) {
        let path = self.platform.data_file("session.json");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(journal) = serde_json::from_str::<Journal>(&raw) else {
            let _ = std::fs::remove_file(&path);
            self.platform.app_log("Removed unreadable session journal.");
            return;
        };
        if journal.version != 1 {
            let _ = std::fs::remove_file(&path);
            return;
        }
        let cur = self.platform.read_proxy();
        let matches_target = cur.enabled()
            && cur
                .server_text()
                .as_deref()
                .map(|s| s.trim() == journal.target.as_str())
                .unwrap_or(false);
        if matches_target {
            match self.platform.apply_proxy(&journal.baseline) {
                Ok(()) => {
                    let _ = std::fs::remove_file(&path);
                    self.platform.app_log(
                        "Recovered Windows proxy settings from an earlier Network Tunnel session.",
                    );
                }
                Err(e) => {
                    self.platform.app_log(&format!(
                        "Could not restore the proxy from the session journal: {e}"
                    ));
                    self.notice(format!(
                        "Network Tunnel found leftover proxy settings from an earlier session but could not restore them.\n\n{e}\n\nOpen Settings > Network & Internet > Proxy to check your proxy."
                    ));
                }
            }
        } else {
            // The user (or another program) changed the proxy after the crash:
            // ownership cannot be established, so leave settings untouched.
            let _ = std::fs::remove_file(&path);
            self.platform.app_log(
                "Discarded an earlier session journal because the Windows proxy was changed.",
            );
        }
    }

    fn repair_stale_proxy(&mut self, report: bool) {
        let cur = self.platform.read_proxy();
        if !cur.enabled() {
            return;
        }
        let Some(srv) = cur.server_text() else {
            return;
        };
        let dead = platform::is_dead_loopback_proxy(&srv, |port| {
            self.platform.probe_port("127.0.0.1", port, PROBE_TIMEOUT)
        });
        if !dead {
            return;
        }
        let disabled = ProxyState::with_values(Some(0), None);
        match self.platform.apply_proxy(&disabled) {
            Ok(()) => self.platform.app_log(&format!(
                "Disabled a leftover local proxy that was not listening ({srv})."
            )),
            Err(e) => {
                self.platform.app_log(&format!(
                    "Could not disable a dead local proxy ({srv}): {e}"
                ));
                if report {
                    self.notice(format!(
                        "A leftover proxy setting points at a local proxy that is not running, and Network Tunnel could not turn it off.\n\n{e}"
                    ));
                }
            }
        }
    }

    fn emit_state(&mut self) {
        self.events.push(Event::State(self.snapshot()));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Last-resort cleanup if the owner thread panics or exits unexpectedly.
        // Restore the WinINet proxy only when it still holds the exact value the
        // engine wrote, so unrelated user changes are never overwritten.
        if let Some(s) = self.session.take() {
            let _ = self.restore_owned_proxy(&s);
            if let Some(b) = s.backend {
                b.stop();
            }
        }
        if let Some(mut p) = self.pending.take() {
            if let Some(b) = p.backend.take() {
                b.stop();
            }
        }
    }
}

fn pending_tail(platform: &dyn Platform, p: &PendingStart) -> String {
    match &p.backend {
        Some(ActiveBackend::NativeGt { log, .. }) => log.tail(6),
        Some(ActiveBackend::Process { .. }) => platform.read_log_tail(&p.log_path, 6),
        _ => String::new(),
    }
}

fn session_tail(platform: &dyn Platform, s: &Session, lines: usize) -> String {
    match &s.backend {
        Some(ActiveBackend::NativeGt { log, .. }) => log.tail(lines),
        Some(ActiveBackend::Process { .. }) => platform.read_log_tail(&s.log_path, lines),
        _ => String::new(),
    }
}

fn compute_wait_note(ignored: &BTreeMap<u32, String>) -> String {
    let mut names: Vec<String> = Vec::new();
    for label in ignored.values() {
        let name = strip_label_suffix(label);
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        String::new()
    } else {
        format!("Reopen to tunnel: {}", names.join(", "))
    }
}

#[cfg(test)]
mod tests;

/// Flushes engine events to the UI channel and wakes the GUI.
pub fn flush_events(engine: &mut Engine, ui_tx: &Sender<Event>, wake: &dyn Fn()) -> bool {
    let events = engine.take_events();
    if events.is_empty() {
        return true;
    }
    let mut ui_alive = true;
    for ev in events {
        if ui_tx.send(ev).is_err() {
            ui_alive = false;
        }
    }
    if ui_alive {
        wake();
    }
    ui_alive
}

/// Creates the two channels used between GUI/tray and the engine thread:
/// `(cmd_tx, cmd_rx)` for commands and `(ui_tx, ui_rx)` for events.
pub fn channels() -> (
    Sender<Command>,
    std::sync::mpsc::Receiver<Command>,
    Sender<Event>,
    std::sync::mpsc::Receiver<Event>,
) {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (ui_tx, ui_rx) = std::sync::mpsc::channel();
    (cmd_tx, cmd_rx, ui_tx, ui_rx)
}

/// Spawns the single engine-owner thread. `cmd_tx` is a clone of the sender
/// paired with `cmd_rx`, used by the engine for internal probe results.
pub fn spawn_engine_thread(
    platform: Arc<dyn Platform>,
    auto_on_arg: bool,
    cmd_tx: Sender<Command>,
    cmd_rx: std::sync::mpsc::Receiver<Command>,
    ui_tx: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    launch: Option<String>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("engine".into())
        .spawn(move || {
            let mut engine = Engine::load(platform, auto_on_arg, cmd_tx);
            engine.startup_with_launch(Instant::now(), launch);
            flush_events(&mut engine, &ui_tx, wake.as_ref());
            let mut last_tick = Instant::now();
            loop {
                if engine.should_exit() {
                    break;
                }
                let now = Instant::now();
                if now.saturating_duration_since(last_tick) >= Duration::from_millis(50) {
                    engine.tick(now);
                }
                let wait = engine.next_tick_delay(Instant::now());
                match cmd_rx.recv_timeout(wait) {
                    Ok(cmd) => {
                        let quit = matches!(cmd, Command::Quit);
                        engine.handle(cmd, Instant::now());
                        engine.tick(Instant::now());
                        if quit && engine.should_exit() {
                            flush_events(&mut engine, &ui_tx, wake.as_ref());
                            break;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        engine.tick(Instant::now());
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        // The GUI is gone: nobody can answer dialogs, so restore
                        // networking and stop owned processes directly.
                        engine.force_shutdown(Instant::now());
                        let _ = flush_events(&mut engine, &ui_tx, &|| {});
                        break;
                    }
                }
                if !flush_events(&mut engine, &ui_tx, wake.as_ref()) {
                    engine.force_shutdown(Instant::now());
                    flush_events(&mut engine, &ui_tx, wake.as_ref());
                    break;
                }
                last_tick = Instant::now();
            }
        })
        .expect("spawn engine thread")
}
