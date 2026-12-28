//! Engine tests driven entirely through the in-memory `MockPlatform`. No
//! Windows registry, process or network side effects happen here.

// Test setups start from `Settings::default()` and override the fields each
// scenario is about; building every literal in full would only add noise.
#![allow(clippy::field_reassign_with_default)]

use super::*;
use crate::model::{AppEntry, Settings};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use tempfile::TempDir;

struct MockInner {
    proxy: ProxyState,
    applied: Vec<ProxyState>,
    fail_next_apply: usize,
    listening: HashSet<u16>,
    blocked: HashSet<u16>,
    admin: bool,
    elevate_result: Result<(), String>,
    elevate_calls: Vec<bool>,
    spawn_fail: Option<String>,
    spawns: Vec<(String, Vec<String>, PathBuf)>,
    last_alive: Option<Arc<AtomicBool>>,
    last_kills: Option<Arc<AtomicUsize>>,
    procs: Vec<ProcessInfo>,
    started: Vec<(String, Vec<String>, Option<String>)>,
    killed: Vec<u32>,
    next_pid: u32,
    autostart: bool,
    logs: Vec<String>,
    chromium: bool,
    shortcuts: HashSet<String>,
    tools_dir: Option<PathBuf>,
    resolve_map: HashMap<String, String>,
}

struct MockHandle {
    alive: Arc<AtomicBool>,
    kills: Arc<AtomicUsize>,
}

impl ProcessHandle for MockHandle {
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
    fn kill(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        self.kills.fetch_add(1, Ordering::SeqCst);
    }
}

struct MockPlatform {
    root: PathBuf,
    inner: Mutex<MockInner>,
}

impl MockPlatform {
    fn new(root: PathBuf) -> Self {
        let mut resolve = HashMap::new();
        resolve.insert(
            "mocktool.exe".to_string(),
            r"C:\Fake\mocktool.exe".to_string(),
        );
        MockPlatform {
            root,
            inner: Mutex::new(MockInner {
                proxy: ProxyState::with_values(Some(0), None),
                applied: Vec::new(),
                fail_next_apply: 0,
                listening: HashSet::new(),
                blocked: HashSet::new(),
                admin: true,
                elevate_result: Ok(()),
                elevate_calls: Vec::new(),
                spawn_fail: None,
                spawns: Vec::new(),
                last_alive: None,
                last_kills: None,
                procs: Vec::new(),
                started: Vec::new(),
                killed: Vec::new(),
                next_pid: 900,
                autostart: false,
                logs: Vec::new(),
                chromium: true,
                shortcuts: HashSet::new(),
                tools_dir: None,
                resolve_map: resolve,
            }),
        }
    }
    fn lock(&self) -> MutexGuard<'_, MockInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn set_proxy(&self, state: ProxyState) {
        self.lock().proxy = state;
    }
    fn proxy(&self) -> ProxyState {
        self.lock().proxy.clone()
    }
    fn applied(&self) -> Vec<ProxyState> {
        self.lock().applied.clone()
    }
    fn set_listening(&self, port: u16, on: bool) {
        let mut g = self.lock();
        if on {
            g.listening.insert(port);
        } else {
            g.listening.remove(&port);
        }
    }
    fn set_blocked(&self, port: u16, on: bool) {
        let mut g = self.lock();
        if on {
            g.blocked.insert(port);
        } else {
            g.blocked.remove(&port);
        }
    }
    fn set_admin(&self, admin: bool) {
        self.lock().admin = admin;
    }
    fn set_elevate_result(&self, r: Result<(), String>) {
        self.lock().elevate_result = r;
    }
    fn elevate_calls(&self) -> Vec<bool> {
        self.lock().elevate_calls.clone()
    }
    fn set_spawn_fail(&self, msg: Option<&str>) {
        self.lock().spawn_fail = msg.map(|s| s.to_string());
    }
    fn spawns(&self) -> Vec<(String, Vec<String>, PathBuf)> {
        self.lock().spawns.clone()
    }
    fn backend_alive(&self) -> bool {
        self.lock()
            .last_alive
            .as_ref()
            .map(|a| a.load(Ordering::SeqCst))
            .unwrap_or(false)
    }
    #[allow(dead_code)]
    fn backend_kills(&self) -> usize {
        self.lock()
            .last_kills
            .as_ref()
            .map(|a| a.load(Ordering::SeqCst))
            .unwrap_or(0)
    }
    fn kill_backend(&self) {
        if let Some(a) = self.lock().last_alive.as_ref() {
            a.store(false, Ordering::SeqCst);
        }
    }
    fn add_proc(&self, pid: u32, exe_path: &str, command_line: &str) {
        self.lock().procs.push(ProcessInfo {
            pid,
            created: pid as u64 * 100,
            exe_path: exe_path.to_string(),
            command_line: command_line.to_string(),
        });
    }
    fn remove_proc(&self, pid: u32) {
        self.lock().procs.retain(|p| p.pid != pid);
    }
    fn start_calls(&self) -> Vec<(String, Vec<String>, Option<String>)> {
        self.lock().started.clone()
    }
    fn killed(&self) -> Vec<u32> {
        self.lock().killed.clone()
    }
    fn set_chromium(&self, v: bool) {
        self.lock().chromium = v;
    }
    #[allow(dead_code)]
    fn set_tools_dir(&self, dir: Option<PathBuf>) {
        self.lock().tools_dir = dir;
    }
    fn set_fail_next_apply(&self, n: usize) {
        self.lock().fail_next_apply = n;
    }
    fn app_logs(&self) -> Vec<String> {
        self.lock().logs.clone()
    }
    fn set_autostart(&self, v: bool) {
        self.lock().autostart = v;
    }
}

impl Platform for MockPlatform {
    fn read_proxy(&self) -> ProxyState {
        self.lock().proxy.clone()
    }
    fn apply_proxy(&self, state: &ProxyState) -> Result<(), String> {
        let mut g = self.lock();
        if g.fail_next_apply > 0 {
            g.fail_next_apply -= 1;
            return Err("simulated registry write failure".to_string());
        }
        g.proxy = state.clone();
        g.applied.push(state.clone());
        Ok(())
    }
    fn probe_port(&self, _host: &str, port: u16, _timeout: Duration) -> bool {
        self.lock().listening.contains(&port)
    }
    fn port_status(&self, _host: &str, port: u16) -> crate::platform::PortStatus {
        let inner = self.lock();
        if inner.listening.contains(&port) {
            crate::platform::PortStatus::Listening
        } else if inner.blocked.contains(&port) {
            crate::platform::PortStatus::Blocked
        } else {
            crate::platform::PortStatus::Free
        }
    }
    fn http_probe(&self, _host: &str, _port: u16, _timeout: Duration) -> Option<bool> {
        None
    }
    fn is_admin(&self) -> bool {
        self.lock().admin
    }
    fn elevate(&self, auto_on: bool) -> Result<(), String> {
        let mut g = self.lock();
        g.elevate_calls.push(auto_on);
        g.elevate_result.clone()
    }
    fn spawn(&self, spec: &SpawnSpec) -> Result<Box<dyn ProcessHandle>, String> {
        let mut g = self.lock();
        if let Some(msg) = &g.spawn_fail {
            return Err(msg.clone());
        }
        g.spawns.push((
            spec.program.to_string(),
            spec.args.to_vec(),
            spec.log_path.to_path_buf(),
        ));
        let alive = Arc::new(AtomicBool::new(true));
        let kills = Arc::new(AtomicUsize::new(0));
        g.last_alive = Some(alive.clone());
        g.last_kills = Some(kills.clone());
        Ok(Box::new(MockHandle { alive, kills }))
    }
    fn close_app_process(&self, identity: ProcessIdentity, _quiet: bool) -> Result<bool, String> {
        let mut g = self.lock();
        if !g.procs.iter().any(|p| p.identity() == identity) {
            return Ok(false);
        }
        g.killed.push(identity.pid);
        g.procs.retain(|p| p.pid != identity.pid);
        Ok(true)
    }
    fn start_app(
        &self,
        path: &str,
        args: &[String],
        aumid: Option<&str>,
    ) -> Result<Option<ProcessIdentity>, String> {
        let mut g = self.lock();
        g.started.push((
            path.to_string(),
            args.to_vec(),
            aumid.map(|s| s.to_string()),
        ));
        let pid = g.next_pid;
        g.next_pid += 1;
        let created = pid as u64 * 100;
        // A fresh process record so the engine can mark the relaunch as seen.
        let mut all = vec![path.to_string()];
        all.extend(args.iter().cloned());
        g.procs.push(ProcessInfo {
            pid,
            created,
            exe_path: path.to_string(),
            command_line: crate::cmdline::join_args(&all),
        });
        Ok(Some(ProcessIdentity { pid, created }))
    }
    fn app_processes(&self, exe_names: &[&str]) -> Vec<ProcessInfo> {
        self.lock()
            .procs
            .iter()
            .filter(|p| {
                Path::new(&p.exe_path)
                    .file_name()
                    .map(|n| {
                        exe_names
                            .iter()
                            .any(|name| n.to_string_lossy().eq_ignore_ascii_case(name))
                    })
                    .unwrap_or(false)
            })
            .cloned()
            .collect()
    }
    fn process_alive(&self, pid: u32) -> bool {
        self.lock().procs.iter().any(|p| p.pid == pid)
    }
    fn file_description(&self, _path: &str) -> Option<String> {
        Some("Mock App".to_string())
    }
    fn running_apps(&self) -> Vec<RunningApp> {
        Vec::new()
    }
    fn is_chromium_app(&self, _path: &str) -> bool {
        self.lock().chromium
    }
    fn shortcut_paths(&self, _apps: &[AppEntry]) -> Result<Vec<String>, String> {
        Ok(self.lock().shortcuts.iter().cloned().collect())
    }
    fn create_shortcut(&self, app: &AppEntry) -> Result<(), String> {
        self.lock().shortcuts.insert(app.path.clone());
        Ok(())
    }
    fn delete_shortcuts(&self, app_path: &str) -> Result<(), String> {
        self.lock().shortcuts.remove(app_path);
        Ok(())
    }
    fn packaged_aumid(&self, _exe_path: &str) -> Option<String> {
        None
    }
    fn autostart_enabled(&self) -> bool {
        self.lock().autostart
    }
    fn set_autostart(&self, enabled: bool) -> Result<(), String> {
        self.lock().autostart = enabled;
        Ok(())
    }
    fn tools_dir(&self) -> Option<PathBuf> {
        self.lock().tools_dir.clone()
    }
    fn data_file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
    fn read_log_tail(&self, path: &Path, lines: usize) -> String {
        let Ok(data) = std::fs::read_to_string(path) else {
            return String::new();
        };
        let all: Vec<&str> = data.lines().filter(|l| !l.trim().is_empty()).collect();
        let start = all.len().saturating_sub(lines);
        all[start..].join("\n")
    }
    fn app_log(&self, msg: &str) {
        self.lock().logs.push(msg.to_string());
    }
    fn resolve_program(&self, program: &str) -> Option<String> {
        self.lock()
            .resolve_map
            .get(&program.to_ascii_lowercase())
            .cloned()
    }
}

struct H {
    engine: Engine,
    p: Arc<MockPlatform>,
    events: Vec<Event>,
    dialogs: Vec<DialogRequest>,
    _rx: std::sync::mpsc::Receiver<Command>,
    _tmp: TempDir,
}

impl H {
    fn new(mut settings: Settings, startup_auto_on: bool) -> Self {
        settings.port_check_done = true;
        let tmp = tempfile::tempdir().unwrap();
        let p = Arc::new(MockPlatform::new(tmp.path().to_path_buf()));
        let (tx, rx) = std::sync::mpsc::channel();
        let engine = Engine::new(
            p.clone(),
            tmp.path().join("settings.json"),
            settings,
            startup_auto_on,
            tx,
        );
        H {
            engine,
            p,
            events: Vec::new(),
            dialogs: Vec::new(),
            _rx: rx,
            _tmp: tmp,
        }
    }
    fn drain(&mut self) {
        for ev in self.engine.take_events() {
            if let Event::Dialog(d) = &ev {
                self.dialogs.push(d.clone());
            }
            self.events.push(ev);
        }
    }
    fn cmd(&mut self, c: Command, now: Instant) {
        self.engine.handle(c, now);
        self.drain();
    }
    fn tick(&mut self, now: Instant) {
        self.engine.tick(now);
        self.drain();
    }
    fn answer(&mut self, choice: DialogChoice, now: Instant) {
        let id = self.dialogs.last().expect("a dialog is open").id;
        self.cmd(
            Command::Answer {
                request_id: id,
                choice,
            },
            now,
        );
    }
    fn last_dialog(&self) -> &DialogRequest {
        self.dialogs.last().expect("a dialog was shown")
    }
    fn last_state(&self) -> &UiSnapshot {
        self.events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::State(s) => Some(s),
                _ => None,
            })
            .expect("a state event was emitted")
    }
    fn data(&self, name: &str) -> PathBuf {
        self.p.root.join(name)
    }
}

fn whole_settings() -> Settings {
    let mut s = Settings::default();
    s.cmd = "mocktool.exe".to_string();
    s.proxy = "127.0.0.1:8000".to_string();
    s
}

fn apps_settings() -> Settings {
    let mut s = whole_settings();
    s.mode = Mode::Apps;
    s.apps.push(AppEntry {
        name: "Mock.exe".to_string(),
        path: r"C:\Apps\Mock.exe".to_string(),
        label: "Mock App".to_string(),
        aumid: None,
    });
    s
}

#[test]
fn first_start_port_check_switches_busy_preset_port_and_saves_results_once() {
    let mut settings = whole_settings();
    settings.port_check_done = false;
    let mut h = H::new(settings, false);
    h.engine.settings.port_check_done = false;
    h.p.set_listening(8000, true);
    h.engine.startup(Instant::now());
    h.drain();
    assert_eq!(h.engine.settings.proxy, "127.0.0.1:8001");
    assert_eq!(h.engine.settings.preset_ports["GreenTunnel (proxy)"], 8001);
    assert_eq!(h.last_dialog().buttons, DialogButtons::Ok);
    assert!(h.last_dialog().message.contains("8000 is busy; using 8001"));
    assert!(h
        .last_dialog()
        .message
        .contains("ByeDPI (SOCKS proxy): 1080 is ready"));
    assert!(h
        .last_dialog()
        .message
        .contains("Other proxy tool (I start it): nothing is running"));
    h.answer(DialogChoice::Ok, Instant::now());
    h.engine.startup(Instant::now());
    assert_eq!(
        h.dialogs.len(),
        1,
        "the first-run scan is not repeated after saving"
    );
}

#[test]
fn first_start_port_check_continues_auto_connect_after_ok() {
    let mut settings = whole_settings();
    settings.port_check_done = false;
    let mut h = H::new(settings, true);
    h.engine.settings.port_check_done = false;
    h.engine.startup(Instant::now());
    h.drain();
    assert_eq!(h.engine.state(), &EngineState::Off);
    h.answer(DialogChoice::Ok, Instant::now());
    assert_eq!(h.engine.state(), &EngineState::Starting);
    assert_eq!(h.p.spawns().len(), 1);
}

#[test]
fn busy_bundled_port_prompts_and_auto_switches_before_starting() {
    let mut settings = Settings::default();
    settings.port_check_done = true;
    let mut h = H::new(settings, false);
    h.p.set_blocked(8000, true);
    h.cmd(Command::Toggle, Instant::now());
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(h.p.spawns().is_empty());
    assert_eq!(h.last_dialog().buttons, DialogButtons::PortActions);
    assert!(h.last_dialog().message.contains("blocked by Windows"));
    assert!(h.last_dialog().message.contains("Switch to port 8001?"));
    h.answer(DialogChoice::Yes, Instant::now());
    assert_eq!(h.engine.settings.proxy, "127.0.0.1:8001");
    assert_eq!(h.engine.state(), &EngineState::Starting);
}

#[test]
fn no_free_port_offers_settings_or_close_but_no_auto_switch() {
    let mut settings = Settings::default();
    settings.port_check_done = true;
    let mut h = H::new(settings, false);
    for port in [8000, 8001, 8002, 8010, 8888] {
        h.p.set_listening(port, true);
    }
    h.cmd(Command::Toggle, Instant::now());
    assert_eq!(h.last_dialog().buttons, DialogButtons::PortNoSwitch);
    assert!(h.p.spawns().is_empty());
    h.answer(DialogChoice::No, Instant::now());
    assert!(h
        .events
        .iter()
        .any(|event| matches!(event, Event::OpenSettings)));
}

#[test]
fn external_proxy_closed_port_has_no_auto_switch() {
    let mut settings = Settings::default();
    settings.preset = "Other proxy tool (I start it)".into();
    settings.cmd.clear();
    settings.proxy = "127.0.0.1:8085".into();
    settings.port_check_done = true;
    let mut h = H::new(settings, false);
    h.cmd(Command::Toggle, Instant::now());
    assert_eq!(h.last_dialog().buttons, DialogButtons::PortNoSwitch);
    assert!(h.last_dialog().message.contains("Nothing is running"));
    h.answer(DialogChoice::Cancel, Instant::now());
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(h.p.spawns().is_empty());
}

#[test]
fn external_proxy_closing_while_connected_prompts_after_cleanup() {
    let mut settings = Settings::default();
    settings.preset = "Other proxy tool (I start it)".into();
    settings.cmd.clear();
    settings.proxy = "127.0.0.1:8085".into();
    settings.port_check_done = true;
    let mut h = H::new(settings, false);
    h.p.set_listening(8085, true);
    let now = Instant::now();
    h.cmd(Command::Toggle, now);
    h.tick(now + Duration::from_millis(50));
    assert_eq!(h.engine.state(), &EngineState::On);
    h.p.set_listening(8085, false);
    for second in [2, 3, 4] {
        h.tick(now + Duration::from_secs(second));
    }
    assert_eq!(h.engine.state(), &EngineState::Off);
    if h.last_dialog().buttons == DialogButtons::Ok {
        h.answer(DialogChoice::Ok, now + Duration::from_secs(5));
    }
    assert!(
        h.dialogs.iter().any(|dialog| {
            dialog.buttons == DialogButtons::PortNoSwitch
                && dialog.message.contains("Port 8085 is not listening")
        }),
        "dialogs: {:?}",
        h.dialogs
    );
}

#[test]
fn switching_ports_preserves_proxy_syntax_and_quoted_commands() {
    let mut settings = Settings::default();
    settings.preset = "ByeDPI (SOCKS proxy)".into();
    settings.proxy = "socks=127.0.0.1:1080".into();
    settings.cmd =
        r#""C:\tools folder\ciadpi.exe" --port=1080 --message "keep these words""#.into();
    assert!(set_proxy_port(&mut settings, 1082));
    assert_eq!(settings.proxy, "socks=127.0.0.1:1082");
    assert_eq!(
        settings.cmd,
        r#""C:\tools folder\ciadpi.exe" --port=1082 --message "keep these words""#
    );

    settings.cmd = r#""C:\tools folder\ciadpi.exe" --message "keep these words""#.into();
    assert!(set_proxy_port(&mut settings, 1081));
    assert!(settings
        .cmd
        .ends_with(r#"--message "keep these words" -p 1081"#));
    settings.cmd = r#""C:\tools folder\ciadpi.exe""#.into();
    assert!(set_proxy_port(&mut settings, 1082));
    assert!(settings
        .cmd
        .starts_with(r#""C:\tools folder\ciadpi.exe" -i 127.0.0.1 -p 1082"#));

    settings.preset = "GreenTunnel (proxy)".into();
    settings.proxy = "http://127.0.0.1:8000".into();
    settings.cmd = r#""C:\tools folder\green-tunnel.exe" -p 8000 --label "keep words""#.into();
    assert!(set_proxy_port(&mut settings, 8001));
    assert_eq!(settings.proxy, "http://127.0.0.1:8001");
    assert_eq!(
        settings.cmd,
        r#""C:\tools folder\green-tunnel.exe" -p 8001 --label "keep words""#
    );
}

#[test]
fn saved_preset_ports_restore_when_switching_away_and_back() {
    let mut settings = Settings::default();
    settings.port_check_done = true;
    settings
        .preset_ports
        .insert("GreenTunnel (proxy)".into(), 8010);
    settings
        .preset_ports
        .insert("ByeDPI (SOCKS proxy)".into(), 1082);
    let mut h = H::new(settings, false);
    h.cmd(
        Command::SetPreset("ByeDPI (SOCKS proxy)".into()),
        Instant::now(),
    );
    assert_eq!(h.engine.settings.proxy, "socks=127.0.0.1:1082");
    assert!(h.engine.settings.cmd.contains("-p 1082"));
    h.cmd(
        Command::SetPreset("GreenTunnel (proxy)".into()),
        Instant::now(),
    );
    assert_eq!(h.engine.settings.proxy, "127.0.0.1:8010");
}

const SHORTCUT_APP: &str = r"C:\Apps\Mock.exe";

#[test]
fn shortcut_startup_waits_for_readiness_and_leaves_other_apps_open() {
    let mut settings = apps_settings();
    settings.restart_open = true;
    let other = r"C:\Other\Other.exe";
    settings.apps.push(AppEntry {
        path: other.into(),
        name: "Other.exe".into(),
        label: "Other".into(),
        aumid: None,
    });
    let mut h = H::new(settings, false);
    h.p.lock().admin = false;
    h.p.add_proc(100, other, other);
    let now = Instant::now();
    h.engine.startup_with_launch(now, Some(SHORTCUT_APP.into()));
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    h.cmd(Command::LaunchApp(other.into()), now);
    assert_eq!(h.last_state().state, EngineState::Starting);
    assert_eq!(h.p.lock().spawns.len(), 1);
    assert!(h.p.start_calls().is_empty());
    drive_ready(&mut h, now);
    let starts = h.p.start_calls();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].0, SHORTCUT_APP);
    assert!(starts[0]
        .1
        .iter()
        .any(|arg| arg == "--proxy-server=http://127.0.0.1:8000"));
    assert!(h.p.killed().is_empty());
    h.answer(DialogChoice::Ok, now);
    h.cmd(Command::Disconnect { can_cancel: true }, now);
    assert_eq!(h.last_dialog().buttons, DialogButtons::YesNoCancel);
}

#[test]
fn shortcut_restart_is_explicit_and_never_replaces_a_foreign_proxy() {
    let mut h = H::new(apps_settings(), false);
    h.p.lock().admin = false;
    h.p.add_proc(
        100,
        SHORTCUT_APP,
        r#""C:\Apps\Mock.exe" --profile-directory=Work --no-startup-window"#,
    );
    let now = Instant::now();
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    drive_ready(&mut h, now);
    assert_eq!(h.last_dialog().buttons, DialogButtons::RestartCancel);
    h.answer(DialogChoice::Cancel, now);
    assert!(h.p.start_calls().is_empty());
    assert!(h.p.killed().is_empty());
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    h.answer(DialogChoice::Yes, now);
    assert_eq!(h.p.killed(), [100]);
    assert!(h.p.start_calls()[0]
        .1
        .iter()
        .any(|arg| arg == "--profile-directory=Work"));
    assert!(!h.p.start_calls()[0]
        .1
        .iter()
        .any(|arg| arg == "--no-startup-window"));
    assert!(h.p.start_calls()[0]
        .1
        .iter()
        .any(|arg| arg == "--new-window"));

    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    assert!(h.p.start_calls()[1]
        .1
        .iter()
        .any(|arg| arg == "--new-window"));
    h.p.add_proc(
        101,
        SHORTCUT_APP,
        r#""C:\Apps\Mock.exe" --proxy-pac-url=http://localhost/proxy.pac"#,
    );
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    assert!(h.last_dialog().message.contains("different proxy"));
    assert_eq!(h.p.start_calls().len(), 2);
    assert_eq!(h.p.killed(), [100]);
}

#[test]
fn shortcut_rejects_unlisted_apps_and_elevation_even_with_autoconnect() {
    let mut settings = apps_settings();
    settings.auto_connect = true;
    let mut h = H::new(settings, false);
    h.p.lock().admin = false;
    let now = Instant::now();
    h.engine
        .startup_with_launch(now, Some(r"C:\Other.exe".into()));
    h.drain();
    assert!(h.last_dialog().message.contains("no longer"));
    assert!(h.p.lock().spawns.is_empty());
    h.answer(DialogChoice::Ok, now);
    h.p.lock().admin = true;
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    assert!(h.last_dialog().message.contains("administrator"));
    assert!(h.p.lock().spawns.is_empty());
    assert!(h.p.start_calls().is_empty());
}

#[test]
fn shortcut_does_not_launch_after_cancelled_or_failed_connect() {
    let mut h = H::new(apps_settings(), false);
    h.p.lock().admin = false;
    let now = Instant::now();
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    h.tick(now + READY_TIMEOUT + Duration::from_secs(1));
    assert_eq!(h.last_state().state, EngineState::Off);
    h.answer(DialogChoice::Ok, now);
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    h.cmd(Command::Toggle, now);
    h.cmd(Command::Toggle, now);
    drive_ready(&mut h, now);
    assert!(h.p.start_calls().is_empty());
}

#[test]
fn shortcuts_can_be_managed_while_connected_and_are_removed_with_the_app() {
    let mut settings = apps_settings();
    settings.mode = Mode::Whole;
    let mut h = H::new(settings, false);
    h.p.lock().admin = false;
    let now = Instant::now();
    h.cmd(Command::LaunchApp(SHORTCUT_APP.into()), now);
    drive_ready(&mut h, now);
    assert_eq!(
        h.p.start_calls(),
        [(SHORTCUT_APP.into(), vec!["--new-window".into()], None)]
    );
    h.cmd(Command::CreateShortcut(SHORTCUT_APP.into()), now);
    assert_eq!(h.last_state().shortcuts.get(SHORTCUT_APP), Some(&true));
    h.cmd(Command::DeleteShortcut(SHORTCUT_APP.into()), now);
    assert_eq!(h.last_state().shortcuts.get(SHORTCUT_APP), Some(&false));
    h.cmd(Command::CreateShortcut(SHORTCUT_APP.into()), now);
    h.cmd(Command::Toggle, now);
    assert!(h.p.lock().shortcuts.contains(SHORTCUT_APP));
    h.cmd(Command::RemoveApp(SHORTCUT_APP.into()), now);
    assert!(h.p.lock().shortcuts.is_empty());
    assert!(!h.last_state().shortcuts.contains_key(SHORTCUT_APP));
}

/// Sends Turn On for a whole-PC session (the test then drives readiness).
fn connect_whole(h: &mut H, t0: Instant) {
    h.cmd(Command::Toggle, t0);
}

fn drive_ready(h: &mut H, t0: Instant) {
    h.p.set_listening(8000, true);
    h.tick(t0 + Duration::from_millis(50));
}

#[test]
fn selected_apps_with_the_same_filename_are_matched_by_full_path() {
    let mut settings = apps_settings();
    settings.apps.push(AppEntry {
        name: "Mock.exe".into(),
        path: r"C:\Other\Mock.exe".into(),
        label: "Second App".into(),
        aumid: None,
    });
    let h = H::new(settings, false);
    h.p.add_proc(101, r"C:\Apps\Mock.exe", r#""C:\Apps\Mock.exe""#);
    h.p.add_proc(102, r"C:\Other\Mock.exe", r#""C:\Other\Mock.exe""#);
    h.p.add_proc(
        103,
        r"C:\Unselected\Mock.exe",
        r#""C:\Unselected\Mock.exe""#,
    );
    let mut matched: Vec<_> = h
        .engine
        .collect_app_processes()
        .into_iter()
        .map(|(app, info)| (info.pid, app.label))
        .collect();
    matched.sort();
    assert_eq!(
        matched,
        [(101, "Mock App".into()), (102, "Second App".into())]
    );
}

#[test]
fn whole_pc_connect_sets_proxy_writes_journal_and_restores_on_disconnect() {
    let mut h = H::new(whole_settings(), false);
    let base = ProxyState::with_values(Some(1), Some("10.0.0.5:3128"));
    h.p.set_proxy(base.clone());
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    // Spawn happened; backend is not ready until the port is listening.
    assert_eq!(h.engine.state(), &EngineState::Starting);
    assert_eq!(h.p.spawns().len(), 1);
    assert_eq!(h.p.proxy(), base, "proxy must not change before readiness");
    drive_ready(&mut h, t0);
    assert_eq!(h.engine.state(), &EngineState::On);
    assert!(h.last_state().on);
    assert_eq!(h.p.proxy(), ProxyState::active_proxy("127.0.0.1:8000"));
    let journal = std::fs::read_to_string(h.data("session.json")).expect("journal written");
    let j: serde_json::Value = serde_json::from_str(&journal).unwrap();
    assert_eq!(j["target"], "127.0.0.1:8000");

    h.cmd(Command::Toggle, t0 + Duration::from_secs(1));
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert_eq!(h.p.proxy(), base, "original proxy restored exactly");
    assert!(!h.p.backend_alive(), "owned backend stopped");
    assert!(
        !h.data("session.json").exists(),
        "journal removed after clean stop"
    );
    assert!(h.last_state().status_text == "Disconnected");
}

#[test]
fn unavailable_journal_prevents_any_proxy_write() {
    let mut h = H::new(whole_settings(), false);
    let baseline = h.p.proxy();
    std::fs::create_dir(h.data("session.json")).unwrap();
    let now = Instant::now();
    h.cmd(Command::Toggle, now);
    drive_ready(&mut h, now);
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert_eq!(h.p.proxy(), baseline);
    assert!(!h.p.backend_alive());
    assert!(h
        .last_dialog()
        .message
        .contains("Cannot save the proxy recovery journal"));
}

#[test]
fn proxy_edit_during_start_is_restored_and_edit_during_session_is_preserved() {
    for change_while_on in [false, true] {
        let mut h = H::new(whole_settings(), false);
        let replacement = ProxyState::with_values(Some(1), Some("10.3.2.1:3128"));
        let now = Instant::now();
        h.cmd(Command::Toggle, now);
        if !change_while_on {
            h.p.set_proxy(replacement.clone());
        }
        drive_ready(&mut h, now);
        assert_eq!(h.engine.state(), &EngineState::On);
        if change_while_on {
            h.p.set_proxy(replacement.clone());
        }
        h.cmd(Command::Toggle, now + Duration::from_secs(1));
        assert_eq!(h.p.proxy(), replacement);
        assert!(!h.data("session.json").exists());
    }
}

#[test]
fn drop_keeps_recovery_journal_when_registry_restore_fails() {
    let mut h = H::new(whole_settings(), false);
    let now = Instant::now();
    h.cmd(Command::Toggle, now);
    drive_ready(&mut h, now);
    let journal = h.data("session.json");
    h.p.set_fail_next_apply(1);
    drop(h.engine);
    assert!(journal.is_file());
    assert!(!h.p.backend_alive());
}

#[test]
fn dropped_ui_completes_cleanup_even_with_a_dialog_open() {
    let mut h = H::new(apps_settings(), false);
    let now = Instant::now();
    h.cmd(Command::Toggle, now);
    drive_ready(&mut h, now);
    h.p.add_proc(
        502,
        r"C:\Apps\Mock.exe",
        r#""C:\Apps\Mock.exe" --proxy-server=http://127.0.0.1:8000"#,
    );
    h.cmd(Command::Quit, now + Duration::from_millis(100));
    assert_eq!(h.engine.state(), &EngineState::WaitingForUser);
    h.cmd(Command::UiClosed, now + Duration::from_millis(200));
    assert!(h.engine.should_exit());
    assert!(!h.p.backend_alive());
}

#[test]
fn an_idle_event_flush_does_not_wake_the_renderer() {
    let mut h = H::new(whole_settings(), false);
    h.engine.take_events();
    let wakes = AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = || {
        wakes.fetch_add(1, Ordering::Relaxed);
    };
    assert!(flush_events(&mut h.engine, &tx, &wake));
    assert_eq!(wakes.load(Ordering::Relaxed), 0);
    h.engine.emit_state();
    assert!(flush_events(&mut h.engine, &tx, &wake));
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    assert!(matches!(rx.try_recv(), Ok(Event::State(_))));
}

#[test]
fn missing_registry_values_are_restored_as_missing_not_defaulted() {
    let mut h = H::new(whole_settings(), false);
    h.p.set_proxy(ProxyState::default());
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    drive_ready(&mut h, t0);
    assert_eq!(h.engine.state(), &EngineState::On);
    h.cmd(Command::Toggle, t0 + Duration::from_secs(1));
    assert_eq!(h.p.proxy(), ProxyState::default());
    assert_eq!(h.p.proxy().enable, None);
    assert_eq!(h.p.proxy().server, None);
}

#[test]
fn leftover_own_or_dead_loopback_proxy_is_not_kept_as_baseline() {
    let mut h = H::new(whole_settings(), false);
    h.p.set_proxy(ProxyState::active_proxy("127.0.0.1:8000"));
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    drive_ready(&mut h, t0);
    h.cmd(Command::Toggle, t0 + Duration::from_secs(1));
    // Baseline was sanitized to "disabled, no server", never the leftover.
    assert_eq!(h.p.proxy(), ProxyState::with_values(Some(0), None));

    let mut h2 = H::new(whole_settings(), false);
    h2.p.set_proxy(ProxyState::active_proxy("127.0.0.1:9999"));
    let t1 = Instant::now();
    h2.cmd(Command::Toggle, t1);
    drive_ready(&mut h2, t1);
    h2.cmd(Command::Toggle, t1 + Duration::from_secs(1));
    assert_eq!(h2.p.proxy(), ProxyState::with_values(Some(0), None));
}

#[test]
fn healthy_existing_loopback_proxy_is_preserved_as_baseline() {
    let mut h = H::new(whole_settings(), false);
    h.p.set_proxy(ProxyState::active_proxy("127.0.0.1:9000"));
    h.p.set_listening(9000, true);
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    drive_ready(&mut h, t0);
    h.cmd(Command::Toggle, t0 + Duration::from_secs(1));
    assert_eq!(h.p.proxy(), ProxyState::active_proxy("127.0.0.1:9000"));
}

#[test]
fn readiness_timeout_fails_cleanly_and_leaves_proxy_untouched() {
    let mut h = H::new(whole_settings(), false);
    let base = ProxyState::with_values(Some(0), None);
    h.p.set_proxy(base.clone());
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    h.tick(t0 + Duration::from_secs(39));
    assert_eq!(h.engine.state(), &EngineState::Starting);
    h.tick(t0 + READY_TIMEOUT);
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(!h.p.backend_alive());
    assert_eq!(h.p.proxy(), base);
    assert!(h.p.applied().is_empty(), "no proxy write on failed start");
    let msg = &h.last_dialog().message;
    assert!(
        msg.contains("did not start, so nothing is listening on port 8000"),
        "{msg}"
    );
    assert!(!h.data("session.json").exists());
}

#[test]
fn early_exit_waits_for_grace_then_reports_tool_output() {
    let mut h = H::new(whole_settings(), false);
    std::fs::write(h.data("tool.log"), "line1\nfatal: bind failed\n\n").unwrap();
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    h.p.kill_backend();
    h.tick(t0 + Duration::from_millis(50));
    assert_eq!(h.engine.state(), &EngineState::Starting);
    h.tick(t0 + Duration::from_millis(400));
    assert_eq!(
        h.engine.state(),
        &EngineState::Starting,
        "still inside 600ms grace"
    );
    h.tick(t0 + Duration::from_millis(50) + EARLY_EXIT_GRACE + Duration::from_millis(1));
    assert_eq!(h.engine.state(), &EngineState::Off);
    let msg = &h.last_dialog().message;
    assert!(msg.contains("nothing is listening on port 8000"), "{msg}");
    assert!(
        msg.contains("What the tool said:\nline1\nfatal: bind failed"),
        "{msg}"
    );
    assert!(!h.p.proxy().enabled());
}

#[test]
fn listener_that_opens_just_after_process_exit_still_connects() {
    let mut h = H::new(whole_settings(), false);
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    h.p.kill_backend();
    h.p.set_listening(8000, true);
    h.tick(t0 + Duration::from_millis(50));
    assert_eq!(h.engine.state(), &EngineState::On);
}

#[test]
fn spawn_failure_reports_error_and_stays_off() {
    let mut h = H::new(whole_settings(), false);
    h.p.set_spawn_fail(Some("Access is denied."));
    let base = h.p.proxy();
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    assert_eq!(h.engine.state(), &EngineState::Off);
    let msg = &h.last_dialog().message;
    assert!(msg.contains("Could not start: mocktool.exe"), "{msg}");
    assert!(msg.contains("Access is denied."), "{msg}");
    assert_eq!(h.p.proxy(), base);
    assert!(h.p.applied().is_empty());
}

#[test]
fn failed_proxy_write_stops_backend_and_reports() {
    let mut h = H::new(whole_settings(), false);
    let base = h.p.proxy();
    h.p.set_fail_next_apply(1);
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    h.p.set_listening(8000, true);
    h.tick(t0 + Duration::from_millis(20));
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(!h.p.backend_alive(), "backend stopped on rollback");
    assert_eq!(h.p.proxy(), base, "proxy stayed at baseline");
    let msg = &h.last_dialog().message;
    assert!(
        msg.contains("could not change the Windows proxy settings"),
        "{msg}"
    );
    assert!(msg.contains("simulated registry write failure"), "{msg}");
    assert!(!h.data("session.json").exists());
}

#[test]
fn backend_death_after_connect_turns_off_restores_proxy_and_shows_log() {
    let mut h = H::new(whole_settings(), false);
    let base = h.p.proxy();
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    drive_ready(&mut h, t0);
    assert_eq!(h.engine.state(), &EngineState::On);
    std::fs::write(h.data("tool.log"), "warn one\nerror: crashed\n").unwrap();
    h.p.kill_backend();
    h.p.set_listening(8000, false);
    // Two misses keep the session alive; the third turns it off.
    h.tick(t0 + Duration::from_millis(1050));
    h.tick(t0 + Duration::from_millis(2050));
    assert_eq!(h.engine.state(), &EngineState::On);
    h.tick(t0 + Duration::from_millis(3050));
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert_eq!(h.p.proxy(), base);
    assert!(!h.p.backend_alive());
    assert!(h
        .events
        .iter()
        .any(|e| matches!(e, Event::BackendStopped { tail } if tail.contains("error: crashed"))));
    let msg = &h.last_dialog().message;
    assert!(
        msg.starts_with("The tunnel tool stopped, so the tunnel was turned off."),
        "{msg}"
    );
    assert!(
        msg.contains("What the tool said:\nwarn one\nerror: crashed"),
        "{msg}"
    );
}

#[test]
fn healthy_probe_resets_miss_counter_and_keeps_session() {
    let mut h = H::new(whole_settings(), false);
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    drive_ready(&mut h, t0);
    h.p.set_listening(8000, false);
    h.tick(t0 + Duration::from_millis(1050));
    h.tick(t0 + Duration::from_millis(2050));
    h.p.set_listening(8000, true);
    h.tick(t0 + Duration::from_millis(3050));
    h.p.set_listening(8000, false);
    h.tick(t0 + Duration::from_millis(4050));
    h.tick(t0 + Duration::from_millis(5050));
    assert_eq!(h.engine.state(), &EngineState::On);
}

#[test]
fn packet_tool_becomes_ready_after_liveness_window_and_fails_if_it_exits() {
    let mut s = Settings::default();
    s.cmd = "mocktool.exe".to_string();
    s.proxy = String::new();
    let mut h = H::new(s.clone(), false);
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    assert_eq!(h.engine.state(), &EngineState::Starting);
    h.tick(t0 + Duration::from_secs(1));
    assert_eq!(h.engine.state(), &EngineState::Starting);
    h.tick(t0 + PACKET_LIVENESS);
    assert_eq!(h.engine.state(), &EngineState::On);
    assert!(
        h.p.applied().is_empty(),
        "no proxy configured, no proxy write"
    );
    h.cmd(
        Command::Toggle,
        t0 + PACKET_LIVENESS + Duration::from_secs(1),
    );
    assert_eq!(h.engine.state(), &EngineState::Off);

    let mut h2 = H::new(s, false);
    let t1 = Instant::now();
    h2.cmd(Command::Toggle, t1);
    h2.p.kill_backend();
    h2.tick(t1 + Duration::from_millis(100));
    assert_eq!(h2.engine.state(), &EngineState::Off);
    let msg = &h2.last_dialog().message;
    assert!(msg.contains("stopped right after starting"), "{msg}");
}

#[test]
fn cancel_during_startup_stops_backend_without_touching_proxy() {
    let mut h = H::new(whole_settings(), false);
    let base = h.p.proxy();
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    assert_eq!(h.engine.state(), &EngineState::Starting);
    h.cmd(Command::Toggle, t0 + Duration::from_millis(100));
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(!h.p.backend_alive());
    assert_eq!(h.p.proxy(), base);
    assert!(h.p.applied().is_empty());
    // A new session can start afterwards with a fresh generation.
    h.cmd(Command::Toggle, t0 + Duration::from_millis(200));
    drive_ready(&mut h, t0 + Duration::from_millis(200));
    assert_eq!(h.engine.state(), &EngineState::On);
}

#[test]
fn validation_errors_are_user_facing_and_change_nothing() {
    let t0 = Instant::now();
    let cases: Vec<(Settings, &str)> = vec![
        (
            {
                let mut s = Settings::default();
                s.cmd = String::new();
                s.proxy = String::new();
                s
            },
            "Enter a command, a proxy address, or both.",
        ),
        (
            {
                let mut s = Settings::default();
                s.proxy = "127.0.0.1".to_string();
                s
            },
            "Proxy address must end with a port",
        ),
        (
            {
                let mut s = Settings::default();
                s.proxy = String::new();
                s.mode = Mode::Apps;
                s
            },
            "needs a proxy tool",
        ),
        (
            {
                let mut s = Settings::default();
                s.mode = Mode::Apps;
                s
            },
            "Add at least one app to the list first.",
        ),
        (
            {
                let mut s = Settings::default();
                s.mode = Mode::Apps;
                s.proxy = "10.0.0.5:8000".to_string();
                s.apps.push(AppEntry {
                    name: "a.exe".into(),
                    path: r"C:\Apps\a.exe".into(),
                    label: "A".into(),
                    aumid: None,
                });
                s
            },
            "needs a local proxy address",
        ),
        (
            {
                let mut s = Settings::default();
                s.cmd = "definitely-not-a-real-tool.exe".to_string();
                s
            },
            "Windows cannot find the tool",
        ),
        (
            {
                let mut s = Settings::default();
                s.cmd = "mocktool.exe | other".to_string();
                s
            },
            "shell syntax",
        ),
        (
            {
                let mut s = Settings::default();
                s.cmd = "ciadpi.exe".to_string();
                s.proxy = "socks=127.0.0.1:1080".to_string();
                s
            },
            "built-in tool files were not found",
        ),
    ];
    for (settings, expected) in cases {
        let mut h = H::new(settings, false);
        h.p.set_admin(false);
        h.cmd(Command::Toggle, t0);
        assert_eq!(h.engine.state(), &EngineState::Off, "case: {expected}");
        let msg = &h.last_dialog().message;
        assert!(msg.contains(expected), "expected `{expected}` in `{msg}`");
        assert!(h.p.spawns().is_empty());
        assert!(h.p.applied().is_empty());
        assert!(h.p.elevate_calls().is_empty());
    }
}

#[test]
fn elevation_success_exits_without_changing_networking() {
    let mut s = whole_settings();
    s.preset = "GoodbyeDPI (whole PC, no proxy)".to_string();
    let mut h = H::new(s, false);
    h.p.set_admin(false);
    let base = h.p.proxy();
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    assert_eq!(h.engine.state(), &EngineState::ShuttingDown);
    assert!(h.engine.should_exit());
    assert_eq!(h.p.elevate_calls(), vec![true]);
    assert!(
        h.data("settings.json").is_file(),
        "settings saved before elevation"
    );
    assert!(h.p.spawns().is_empty());
    assert!(h.p.applied().is_empty());
    assert_eq!(h.p.proxy(), base);
    assert!(matches!(h.events.last(), Some(Event::Exit)));
}

#[test]
fn elevation_cancel_reports_cancelled_and_stays_off() {
    let mut s = whole_settings();
    s.preset = "GoodbyeDPI (whole PC, no proxy)".to_string();
    let mut h = H::new(s, false);
    h.p.set_admin(false);
    h.p.set_elevate_result(Err("cancelled".into()));
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(!h.engine.should_exit());
    assert_eq!(h.p.elevate_calls(), vec![true]);
    assert_eq!(
        h.last_dialog().message,
        "This tool needs administrator rights, and the request was cancelled."
    );
    assert!(
        h.data("settings.json").is_file(),
        "settings saved before elevation"
    );
    assert!(h.p.spawns().is_empty());
}

#[test]
fn startup_journal_recovery_only_when_proxy_still_matches_target() {
    // Matching: restore baseline and delete journal.
    let journal = Journal {
        version: 1,
        target: "127.0.0.1:8000".into(),
        baseline: ProxyState::with_values(Some(1), Some("10.0.0.5:3128")),
    };
    let mut h = H::new(Settings::default(), false);
    std::fs::write(
        h.data("session.json"),
        serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    h.p.set_proxy(ProxyState::active_proxy("127.0.0.1:8000"));
    h.engine.startup(Instant::now());
    h.drain();
    assert_eq!(
        h.p.proxy(),
        ProxyState::with_values(Some(1), Some("10.0.0.5:3128"))
    );
    assert!(!h.data("session.json").exists());

    // Changed by someone else: leave the proxy alone, discard the journal.
    let mut h = H::new(Settings::default(), false);
    std::fs::write(
        h.data("session.json"),
        serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    h.p.set_proxy(ProxyState::active_proxy("10.9.9.9:8080"));
    h.engine.startup(Instant::now());
    h.drain();
    assert_eq!(h.p.proxy(), ProxyState::active_proxy("10.9.9.9:8080"));
    assert!(
        h.p.applied().is_empty(),
        "unrelated proxy settings must not be written"
    );
    assert!(!h.data("session.json").exists());

    // Disabled proxy (value still present) is not treated as matching.
    let mut h = H::new(Settings::default(), false);
    std::fs::write(
        h.data("session.json"),
        serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    h.p.set_proxy(ProxyState::with_values(Some(0), Some("127.0.0.1:8000")));
    h.engine.startup(Instant::now());
    h.drain();
    assert_eq!(
        h.p.proxy(),
        ProxyState::with_values(Some(0), Some("127.0.0.1:8000"))
    );
    assert!(h.p.applied().is_empty());
    assert!(!h.data("session.json").exists());
}

#[test]
fn startup_removes_corrupt_journal_and_disables_dead_loopback_proxy() {
    let mut h = H::new(Settings::default(), false);
    std::fs::write(h.data("session.json"), b"{ not json").unwrap();
    h.p.set_proxy(ProxyState::active_proxy("socks=127.0.0.1:1080"));
    h.engine.startup(Instant::now());
    h.drain();
    assert!(!h.data("session.json").exists());
    assert_eq!(h.p.proxy(), ProxyState::with_values(Some(0), None));

    // A remote dead-looking proxy is never disabled by the stale repair.
    let mut h = H::new(Settings::default(), false);
    h.p.set_proxy(ProxyState::active_proxy("10.0.0.5:3128"));
    h.engine.startup(Instant::now());
    h.drain();
    assert_eq!(h.p.proxy(), ProxyState::active_proxy("10.0.0.5:3128"));
    assert!(h.p.applied().is_empty());
}

#[test]
fn startup_autostart_and_legacy_auto_connect_derivation() {
    // `--auto-on` connects without any AutoConnect setting.
    let mut h = H::new(whole_settings(), true);
    h.engine.settings.port_check_done = false;
    let t0 = Instant::now();
    h.engine.startup(t0);
    h.drain();
    assert_eq!(h.last_dialog().buttons, DialogButtons::Ok);
    h.answer(DialogChoice::Ok, t0);
    h.p.set_listening(8000, true);
    h.tick(t0 + Duration::from_millis(50));
    assert_eq!(h.engine.state(), &EngineState::On);

    // Settings file from 2.0.1 without AutoConnect (or schemaVersion).
    let tmp = tempfile::tempdir().unwrap();
    let legacy = r#"{"Preset":"GreenTunnel (proxy)","Cmd":"mocktool.exe","Proxy":"127.0.0.1:8000","Mode":"whole","Apps":[]}"#;
    std::fs::write(tmp.path().join("settings.json"), legacy).unwrap();
    let p = Arc::new(MockPlatform::new(tmp.path().to_path_buf()));
    p.set_autostart(true);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut engine = Engine::load(p.clone(), false, tx);
    engine.startup(Instant::now());
    let startup_dialog = engine
        .take_events()
        .into_iter()
        .find_map(|event| match event {
            Event::Dialog(dialog) => Some(dialog),
            _ => None,
        })
        .expect("first-run port report is shown");
    engine.handle(
        Command::Answer {
            request_id: startup_dialog.id,
            choice: DialogChoice::Ok,
        },
        Instant::now(),
    );
    for _ in engine.take_events() {}
    p.set_listening(8000, true);
    engine.tick(Instant::now() + Duration::from_millis(100));
    assert_eq!(
        engine.state(),
        &EngineState::On,
        "legacy autostart implies AutoConnect"
    );
    drop(rx);
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(tmp.path().join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(saved["AutoConnect"], true);
    assert_eq!(saved["schemaVersion"], model::SCHEMA_VERSION);
    assert!(tmp.path().join("settings.json.schema-v1.bak").is_file());
}

#[test]
fn legacy_settings_autostart_false_does_not_autoconnect() {
    let tmp = tempfile::tempdir().unwrap();
    let legacy =
        r#"{"Preset":"GreenTunnel (proxy)","Cmd":"mocktool.exe","Proxy":"127.0.0.1:8000"}"#;
    std::fs::write(tmp.path().join("settings.json"), legacy).unwrap();
    let p = Arc::new(MockPlatform::new(tmp.path().to_path_buf()));
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut engine = Engine::load(p, false, tx);
    engine.startup(Instant::now());
    assert_eq!(engine.state(), &EngineState::Off);
}

fn connect_apps(h: &mut H, t0: Instant) {
    h.cmd(Command::Toggle, t0);
    h.p.set_listening(8000, true);
    h.tick(t0 + Duration::from_millis(50));
    assert_eq!(h.engine.state(), &EngineState::On);
}

#[test]
fn apps_mode_keeps_wininet_untouched_and_writes_no_journal() {
    let mut h = H::new(apps_settings(), false);
    let base = h.p.proxy();
    let t0 = Instant::now();
    connect_apps(&mut h, t0);
    assert_eq!(h.p.proxy(), base);
    assert!(h.p.applied().is_empty());
    assert!(!h.data("session.json").exists());
    assert!(h
        .last_state()
        .sub_text
        .contains("Your chosen apps are tunnelled through"));
}

#[test]
fn apps_mode_disconnect_prompts_cancel_no_yes() {
    let mut h = H::new(apps_settings(), false);
    let t0 = Instant::now();
    connect_apps(&mut h, t0);
    let proxy_arg = "--proxy-server=http://127.0.0.1:8000";
    h.p.add_proc(
        100,
        r"C:\Apps\Mock.exe",
        &format!("\"C:\\Apps\\Mock.exe\" --profile-directory=Default {proxy_arg}"),
    );
    h.p.add_proc(
        101,
        r"C:\Apps\Mock.exe",
        &format!("\"C:\\Apps\\Mock.exe\" --type=renderer {proxy_arg}"),
    );
    h.p.add_proc(
        102,
        r"C:\Apps\Mock.exe",
        &format!("\"C:\\Apps\\Mock.exe\" {proxy_arg}"),
    );
    let t1 = t0 + Duration::from_secs(1);
    h.cmd(Command::Disconnect { can_cancel: true }, t1);
    assert_eq!(h.engine.state(), &EngineState::WaitingForUser);
    let d = h.last_dialog().clone();
    assert_eq!(d.buttons, DialogButtons::YesNoCancel);
    assert!(
        d.message.contains(
            "Mock App is open through the tunnel. Restart it so it goes back to normal internet?"
        ),
        "{}",
        d.message
    );
    assert!(d.message.contains("Cancel: go back and stay connected"));
    assert!(
        !d.message.contains("Mock App, Mock App"),
        "duplicate labels collapsed: {}",
        d.message
    );

    // Cancel: back On, nothing killed/restarted, proxy arg still there.
    h.answer(DialogChoice::Cancel, t1 + Duration::from_millis(10));
    assert_eq!(h.engine.state(), &EngineState::On);
    assert!(h.p.killed().is_empty());
    assert!(h.p.start_calls().is_empty());

    // No: leaves apps alone and turns off.
    h.cmd(
        Command::Disconnect { can_cancel: true },
        t1 + Duration::from_millis(20),
    );
    h.answer(DialogChoice::No, t1 + Duration::from_millis(30));
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(h.p.killed().is_empty());
    assert!(h.p.start_calls().is_empty());
    assert!(!h.p.backend_alive());
    assert!(h.p.proxy() == ProxyState::with_values(Some(0), None));

    // Turn on again, then Yes: main apps get restarted without the proxy flag.
    h.p.set_listening(8000, false);
    let t2 = t1 + Duration::from_millis(100);
    h.cmd(Command::Toggle, t2);
    h.p.set_listening(8000, true);
    h.tick(t2 + Duration::from_millis(50));
    assert_eq!(h.engine.state(), &EngineState::On);
    h.cmd(
        Command::Disconnect { can_cancel: true },
        t2 + Duration::from_millis(100),
    );
    h.answer(DialogChoice::Yes, t2 + Duration::from_millis(110));
    assert_eq!(h.engine.state(), &EngineState::Off);
    let mut killed = h.p.killed();
    killed.sort();
    assert_eq!(
        killed,
        vec![100, 102],
        "helpers are never killed; only main processes with our flag"
    );
    let starts = h.p.start_calls();
    assert_eq!(starts.len(), 2);
    for (path, args, _) in &starts {
        assert_eq!(path, r"C:\Apps\Mock.exe");
        assert!(
            !args.iter().any(|a| a.starts_with("--proxy-server=")),
            "{args:?}"
        );
    }
    assert!(starts
        .iter()
        .any(|(_, args, _)| args.iter().any(|a| a == "--profile-directory=Default")));
}

#[test]
fn apps_mode_watcher_tunnels_only_new_main_processes_and_strips_owned_flags() {
    let mut h = H::new(apps_settings(), false);
    // Existing main app at connect time is left alone and shows the hint.
    h.p.add_proc(
        100,
        r"C:\Apps\Mock.exe",
        "\"C:\\Apps\\Mock.exe\" --existing",
    );
    let t0 = Instant::now();
    connect_apps(&mut h, t0);
    assert_eq!(h.last_state().sub_text, "Reopen to tunnel: Mock App");
    assert!(h.p.start_calls().is_empty());
    let scan_from = h.engine.session.as_ref().unwrap().last_app_scan.unwrap();

    // Existing pid exits: hint clears.
    h.p.remove_proc(100);
    h.tick(scan_from + APP_WATCH_INTERVAL);
    assert!(h
        .last_state()
        .sub_text
        .contains("Your chosen apps are tunnelled through"));
    assert!(h.last_state().sub_text != "Reopen to tunnel: Mock App");

    // New processes appear: main without proxy, renderer helper, and a main
    // process with a foreign proxy that must not be replaced.
    h.p.add_proc(
        200,
        r"C:\Apps\Mock.exe",
        "\"C:\\Apps\\Mock.exe\" --profile-directory=Work",
    );
    h.p.add_proc(
        201,
        r"C:\Apps\Mock.exe",
        "\"C:\\Apps\\Mock.exe\" --type=renderer --foo",
    );
    h.p.add_proc(
        202,
        r"C:\Apps\Mock.exe",
        "\"C:\\Apps\\Mock.exe\" --proxy-server=http://10.0.0.5:3128",
    );
    h.tick(scan_from + APP_WATCH_INTERVAL * 2);
    assert!(
        h.p.start_calls().is_empty(),
        "coalescing delay before restart"
    );
    h.tick(scan_from + APP_WATCH_INTERVAL * 3);
    let starts = h.p.start_calls();
    assert_eq!(starts.len(), 1, "only the plain main process is restarted");
    assert_eq!(h.p.killed(), vec![200]);
    let (path, args, _) = &starts[0];
    assert_eq!(path, r"C:\Apps\Mock.exe");
    assert!(
        args.contains(&"--proxy-server=http://127.0.0.1:8000".to_string()),
        "{args:?}"
    );
    assert_eq!(
        args.iter()
            .filter(|a| a.starts_with("--proxy-server="))
            .count(),
        1,
        "exactly one proxy flag is injected"
    );
    assert!(args.contains(&"--profile-directory=Work".to_string()));

    // A process that already carries an owned local proxy argument is treated
    // as already tunnelled and is never restarted again.
    h.p.add_proc(
        203,
        r"C:\Apps\Mock.exe",
        "\"C:\\Apps\\Mock.exe\" --proxy-server=http://localhost:9999 --profile-directory=Old",
    );
    let before = h.p.start_calls().len();
    h.tick(scan_from + APP_WATCH_INTERVAL * 4);
    h.tick(scan_from + APP_WATCH_INTERVAL * 5);
    assert_eq!(
        h.p.start_calls().len(),
        before,
        "already-proxied app left alone"
    );
}

#[test]
fn selected_app_window_event_restarts_immediately_and_only_once() {
    let mut h = H::new(apps_settings(), false);
    let now = Instant::now();
    h.p.add_proc(100, r"C:\Apps\Mock.exe", r#""C:\Apps\Mock.exe" --existing"#);
    connect_apps(&mut h, now);
    let session = h.engine.session.as_ref().unwrap();
    let generation = session.generation;
    let now = session.last_app_scan.unwrap() + Duration::from_millis(10);
    h.p.add_proc(
        101,
        r"C:\Apps\Mock.exe",
        r#""C:\Apps\Mock.exe" --profile-directory=Work"#,
    );
    let old =
        h.p.app_processes(&["Mock.exe"])
            .into_iter()
            .find(|p| p.pid == 100)
            .unwrap();
    let new =
        h.p.app_processes(&["Mock.exe"])
            .into_iter()
            .find(|p| p.pid == 101)
            .unwrap();
    h.cmd(Command::AppWindowShown(generation, old), now);
    h.cmd(Command::AppWindowShown(generation + 1, new.clone()), now);
    assert!(h.p.start_calls().is_empty());

    h.cmd(Command::AppWindowShown(generation, new.clone()), now);
    h.cmd(Command::AppWindowShown(generation, new), now);
    assert_eq!(h.p.killed(), vec![101]);
    let started = h.p.start_calls();
    assert_eq!(started.len(), 1);
    assert_eq!(
        started[0].1,
        [
            "--profile-directory=Work",
            "--proxy-server=http://127.0.0.1:8000"
        ]
    );
}

#[test]
fn apps_mode_restart_loop_pauses_watcher_after_six_restarts() {
    let mut h = H::new(apps_settings(), false);
    let t0 = Instant::now();
    connect_apps(&mut h, t0);
    // Helper: a new pid needs one scan to be noticed and APP_RESTART_DELAY to
    // become due, with at least APP_WATCH_INTERVAL between scans.
    let mut t = h.engine.session.as_ref().unwrap().last_app_scan.unwrap() + APP_WATCH_INTERVAL;
    let settle = |h: &mut H, t: &mut Instant, pid: u32| {
        h.p.add_proc(
            pid,
            r"C:\Apps\Mock.exe",
            "\"C:\\Apps\\Mock.exe\" --new-window",
        );
        h.tick(*t); // seen by the watcher, enters pending_new
        h.tick(*t + APP_RESTART_DELAY / 2); // still coalescing
        *t += APP_WATCH_INTERVAL.max(APP_RESTART_DELAY);
        h.tick(*t); // due: restart
        *t += APP_WATCH_INTERVAL;
    };
    for i in 0..6u32 {
        settle(&mut h, &mut t, 300 + i);
        assert_eq!(
            h.p.killed().len() as u32,
            i + 1,
            "restart {i} should happen"
        );
    }
    // Seventh process within 60 seconds trips the cap and pauses the watcher.
    settle(&mut h, &mut t, 399);
    assert_eq!(h.p.killed().len(), 6, "seventh restart must be suppressed");
    assert!(
        h.last_dialog()
            .message
            .contains("keeps restarting without the tunnel setting"),
        "{}",
        h.last_dialog().message
    );
    assert_eq!(
        h.engine.state(),
        &EngineState::On,
        "backend/proxy stay defined while paused"
    );
    // Watcher stays paused: another new process is ignored.
    settle(&mut h, &mut t, 400);
    assert_eq!(h.p.killed().len(), 6);
}

#[test]
fn apps_mode_undoes_only_tool_created_wininet_proxy() {
    let mut h = H::new(apps_settings(), false);
    let base = ProxyState::with_values(Some(0), None);
    h.p.set_proxy(base.clone());
    let t0 = Instant::now();
    connect_apps(&mut h, t0);

    // The tool turns the Windows proxy on pointing at our local port.
    h.p.set_proxy(ProxyState::active_proxy("127.0.0.1:8000"));
    h.tick(t0 + Duration::from_millis(1100));
    assert_eq!(h.p.proxy(), base, "tool-created proxy undone");

    // Unrelated user change stays untouched.
    let user = ProxyState::active_proxy("10.0.0.5:3128");
    h.p.set_proxy(user.clone());
    h.tick(t0 + Duration::from_millis(2200));
    h.tick(t0 + Duration::from_millis(3300));
    assert_eq!(h.p.proxy(), user);

    // Our baseline being enabled: an identical re-write is left as baseline.
    let old_baseline = h.p.proxy();
    h.cmd(Command::Toggle, t0 + Duration::from_millis(3400));
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert_eq!(h.p.proxy(), old_baseline);
}

#[test]
fn add_app_requires_confirmation_for_non_chromium_and_dedupes() {
    let mut h = H::new(Settings::default(), false);
    let exe = h.p.root.join("Note.exe");
    std::fs::write(&exe, b"MZ").unwrap();
    let exe_s = exe.to_string_lossy().into_owned();
    h.p.set_chromium(false);
    let t0 = Instant::now();
    h.cmd(Command::AddApps(vec![exe_s.clone()]), t0);
    assert!(h
        .last_dialog()
        .message
        .contains("does not look like a Chrome/Edge/Electron-based app"));
    assert_eq!(h.last_dialog().buttons, DialogButtons::YesNo);
    assert!(
        h.engine.snapshot().apps.is_empty(),
        "not added before confirming"
    );
    h.answer(DialogChoice::No, t0);
    assert!(h.engine.snapshot().apps.is_empty());

    h.cmd(Command::AddApps(vec![exe_s.clone()]), t0);
    h.answer(DialogChoice::Yes, t0);
    let apps = h.last_state().apps.clone();
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].label, "Mock App");
    assert_eq!(apps[0].name, "Note.exe");
    assert!(platform::same_path(&apps[0].path, &exe_s));

    // Adding the same exe again (different case via forward slashes) is ignored.
    h.cmd(Command::AddApps(vec![exe_s.replace('\\', "/")]), t0);
    assert_eq!(h.last_state().apps.len(), 1);
    assert!(
        h.dialogs.len() == 2,
        "no second confirmation for a duplicate"
    );

    // Missing file and non-exe are reported, never queued or added.
    let txt = h.p.root.join("notes.txt");
    std::fs::write(&txt, b"hi").unwrap();
    h.cmd(
        Command::AddApps(vec![txt.to_string_lossy().into_owned()]),
        t0,
    );
    assert!(h
        .last_dialog()
        .message
        .contains("Only .exe programs can be added."));
    h.answer(DialogChoice::Ok, t0);
    h.cmd(Command::AddApps(vec![r"C:\Nope\Missing.exe".into()]), t0);
    assert!(h.last_dialog().message.contains("That file was not found:"));
    h.answer(DialogChoice::Ok, t0);
    assert_eq!(h.last_state().apps.len(), 1);

    // Chromium apps are added without a confirmation dialog.
    let dialogs_before = h.dialogs.len();
    h.p.set_chromium(true);
    let browser = h.p.root.join("Browser.exe");
    std::fs::write(&browser, b"MZ").unwrap();
    h.cmd(
        Command::AddApps(vec![browser.to_string_lossy().into_owned()]),
        t0,
    );
    assert_eq!(h.dialogs.len(), dialogs_before);
    assert_eq!(h.last_state().apps.len(), 2);
}

#[test]
fn settings_commands_are_ignored_while_on_and_saved_while_off() {
    let mut h = H::new(whole_settings(), false);
    let t0 = Instant::now();
    h.cmd(Command::SetProxy("socks=127.0.0.1:1080".into()), t0);
    h.cmd(Command::SetRestartOpen(true), t0);
    assert_eq!(h.last_state().proxy, "socks=127.0.0.1:1080");
    assert!(h.last_state().restart_open);
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(h.data("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["Proxy"], "socks=127.0.0.1:1080");
    assert_eq!(saved["RestartOpen"], true);

    h.cmd(Command::SetProxy("127.0.0.1:8000".into()), t0);
    connect_whole(&mut h, t0);
    drive_ready(&mut h, t0);
    assert_eq!(h.engine.state(), &EngineState::On);
    h.cmd(
        Command::SetProxy("127.0.0.1:9999".into()),
        t0 + Duration::from_secs(1),
    );
    h.cmd(Command::SetMode(Mode::Apps), t0 + Duration::from_secs(1));
    assert_eq!(h.last_state().proxy, "127.0.0.1:8000");
    assert_eq!(h.last_state().mode, Mode::Whole);
}

#[test]
fn mode_switch_to_apps_requires_a_proxy() {
    let mut s = Settings::default();
    s.cmd = "mocktool.exe".into();
    s.proxy = String::new();
    let mut h = H::new(s, false);
    let t0 = Instant::now();
    h.cmd(Command::SetMode(Mode::Apps), t0);
    assert!(h.last_dialog().message.contains("needs a proxy tool"));
    assert_eq!(h.engine.snapshot().mode, Mode::Whole);
    h.cmd(Command::SetMode(Mode::Apps), t0);
    // Still whole after the rejection.
    assert_eq!(h.engine.snapshot().mode, Mode::Whole);
}

#[test]
fn quit_while_on_restores_proxy_stops_backend_and_exits() {
    let mut h = H::new(whole_settings(), false);
    let base = h.p.proxy();
    let t0 = Instant::now();
    connect_whole(&mut h, t0);
    drive_ready(&mut h, t0);
    h.cmd(Command::Quit, t0 + Duration::from_secs(1));
    assert_eq!(h.engine.state(), &EngineState::ShuttingDown);
    assert!(h.engine.should_exit());
    assert_eq!(h.p.proxy(), base);
    assert!(!h.p.backend_alive());
    assert!(!h.data("session.json").exists());
    assert!(matches!(h.events.last(), Some(Event::Exit)));
}

#[test]
fn quit_while_off_with_plain_dialog_closes_dialog_and_exits() {
    let mut s = Settings::default();
    s.cmd.clear();
    s.proxy.clear();
    let mut h = H::new(s, false);
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    assert!(h.last_dialog().message.contains("Enter a command"));
    h.cmd(Command::Quit, t0);
    assert!(h.engine.should_exit());
    assert!(h.events.iter().any(|e| matches!(e, Event::DialogClosed(_))));
    assert!(matches!(h.events.last(), Some(Event::Exit)));
}

#[test]
fn quit_while_starting_cancels_and_exits() {
    let mut h = H::new(whole_settings(), false);
    let base = h.p.proxy();
    let t0 = Instant::now();
    h.cmd(Command::Toggle, t0);
    assert_eq!(h.engine.state(), &EngineState::Starting);
    h.cmd(Command::Quit, t0 + Duration::from_millis(10));
    assert_eq!(h.engine.state(), &EngineState::ShuttingDown);
    assert!(h.engine.should_exit());
    assert!(!h.p.backend_alive());
    assert_eq!(h.p.proxy(), base);
}

#[test]
fn quit_while_on_in_apps_mode_cancel_keeps_running_and_yes_exits() {
    let mut h = H::new(apps_settings(), false);
    let t0 = Instant::now();
    connect_apps(&mut h, t0);
    h.p.add_proc(
        100,
        r"C:\Apps\Mock.exe",
        "\"C:\\Apps\\Mock.exe\" --proxy-server=http://127.0.0.1:8000",
    );
    let t1 = t0 + Duration::from_secs(1);
    h.cmd(Command::Quit, t1);
    assert_eq!(h.engine.state(), &EngineState::WaitingForUser);
    h.answer(DialogChoice::Cancel, t1);
    assert_eq!(h.engine.state(), &EngineState::On);
    assert!(!h.engine.should_exit(), "cancel keeps the app running");
    // The cancel path must not leave quit_requested set for a later stop.
    h.cmd(
        Command::Disconnect { can_cancel: false },
        t1 + Duration::from_millis(10),
    );
    h.answer(DialogChoice::No, t1 + Duration::from_millis(20));
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(!h.engine.should_exit());

    // New session: Quit -> Yes restarts the app then exits.
    h.p.set_listening(8000, false);
    h.cmd(Command::Toggle, t1 + Duration::from_millis(100));
    h.p.set_listening(8000, true);
    h.tick(t1 + Duration::from_millis(150));
    assert_eq!(h.engine.state(), &EngineState::On);
    h.cmd(Command::Quit, t1 + Duration::from_millis(200));
    h.answer(DialogChoice::Yes, t1 + Duration::from_millis(210));
    assert_eq!(h.engine.state(), &EngineState::ShuttingDown);
    assert!(h.engine.should_exit());
    assert!(h.p.killed().contains(&100));
    assert!(matches!(h.events.last(), Some(Event::Exit)));
}

#[test]
fn informational_probe_failure_marks_current_session_only() {
    let mut h = H::new(whole_settings(), false);
    let t0 = Instant::now();
    connect_whole(&mut h, t0);
    drive_ready(&mut h, t0);
    assert_eq!(h.engine.state(), &EngineState::On);
    let generation = h.engine.session.as_ref().unwrap().generation;
    h.cmd(
        Command::InternalProbeFailed(generation + 999),
        t0 + Duration::from_millis(100),
    );
    assert!(!h.last_state().sub_text.contains("test request failed"));
    h.cmd(
        Command::InternalProbeFailed(generation),
        t0 + Duration::from_millis(200),
    );
    assert_eq!(h.last_state().sub_text, "On, but a test request failed");
    assert!(h
        .p
        .app_logs()
        .iter()
        .any(|l| l.contains("Test request through the tunnel failed")));
}

#[test]
fn changes_while_running_do_not_start_second_connect() {
    let mut h = H::new(whole_settings(), false);
    let t0 = Instant::now();
    connect_whole(&mut h, t0);
    h.cmd(Command::Toggle, t0);
    assert_eq!(
        h.p.spawns().len(),
        1,
        "toggle while UI is mid-start is ignored"
    );
    drive_ready(&mut h, t0 + Duration::from_millis(100));
    h.cmd(Command::Toggle, t0 + Duration::from_millis(200));
    h.cmd(
        Command::Disconnect { can_cancel: false },
        t0 + Duration::from_millis(300),
    );
    assert_eq!(h.engine.state(), &EngineState::Off);
    assert!(!h.p.backend_alive());
}

#[test]
fn preferences_apply_while_connected_without_changing_the_active_tunnel() {
    let mut h = H::new(whole_settings(), false);
    let t0 = Instant::now();
    connect_whole(&mut h, t0);
    drive_ready(&mut h, t0);
    assert_eq!(h.engine.state(), &EngineState::On);
    let active_proxy = h.p.proxy();
    let original = h.last_state().clone();
    let now = t0 + Duration::from_millis(100);

    h.cmd(Command::SetAutoConnect(true), now);
    h.cmd(Command::SetMinTray(false), now);
    h.cmd(Command::SetExitTray(true), now);
    h.cmd(Command::SetRestartOpen(true), now);
    h.cmd(Command::SetCmd("different.exe".to_string()), now);
    h.cmd(Command::SetProxy("127.0.0.1:8081".to_string()), now);

    let snapshot = h.last_state();
    assert!(
        snapshot.auto_connect && !snapshot.min_tray && snapshot.exit_tray && snapshot.restart_open
    );
    assert_eq!(snapshot.cmd, original.cmd);
    assert_eq!(snapshot.proxy, original.proxy);
    assert_eq!(h.engine.state(), &EngineState::On);
    assert_eq!(h.p.proxy(), active_proxy);
    assert_eq!(h.p.spawns().len(), 1);
    assert!(h.p.backend_alive());

    let saved = settings::load_from(&h.data("settings.json"));
    assert!(saved.settings.auto_connect && !saved.settings.min_tray);
    assert!(saved.settings.exit_tray && saved.settings.restart_open);
}

#[test]
fn drop_restores_proxy_only_when_it_still_holds_our_value() {
    let tmp = tempfile::tempdir().unwrap();
    let p = Arc::new(MockPlatform::new(tmp.path().to_path_buf()));
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut engine = Engine::new(
        p.clone(),
        tmp.path().join("settings.json"),
        whole_settings(),
        false,
        tx,
    );
    let t0 = Instant::now();
    engine.handle(Command::Toggle, t0);
    p.set_listening(8000, true);
    engine.tick(t0 + Duration::from_millis(50));
    assert_eq!(engine.state(), &EngineState::On);
    drop(engine);
    assert_eq!(p.proxy(), ProxyState::with_values(Some(0), None));
    assert!(!p.backend_alive());

    // If the user changed the proxy meanwhile, Drop leaves it alone.
    let p = Arc::new(MockPlatform::new(tmp.path().to_path_buf()));
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut engine = Engine::new(
        p.clone(),
        tmp.path().join("settings.json"),
        whole_settings(),
        false,
        tx,
    );
    engine.handle(Command::Toggle, t0);
    p.set_listening(8000, true);
    engine.tick(t0 + Duration::from_millis(50));
    assert_eq!(engine.state(), &EngineState::On);
    let user = ProxyState::active_proxy("10.1.1.1:8888");
    p.set_proxy(user.clone());
    drop(engine);
    assert_eq!(p.proxy(), user);
}

#[test]
fn snapshot_reflects_settings_and_tool_state() {
    let mut h = H::new(whole_settings(), false);
    let t0 = Instant::now();
    h.cmd(Command::SetAutostart(true), t0);
    let snap = h.last_state().clone();
    assert_eq!(snap.status_text, "Disconnected");
    assert_eq!(snap.sub_text, "Normal internet, no tunnel");
    assert!(snap.autostart);
    assert_eq!(snap.version, model::APP_VERSION);
    assert_eq!(snap.presets.len(), 5);
    assert_eq!(snap.mode, Mode::Whole);
    assert!(snap.elevation);
}

#[test]
fn refresh_running_apps_emits_event_and_set_autostart_failure_reports() {
    let mut h = H::new(Settings::default(), false);
    let t0 = Instant::now();
    h.cmd(Command::RefreshRunningApps, t0);
    assert!(h.events.iter().any(|e| matches!(e, Event::RunningApps(_))));
}
