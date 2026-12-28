//! Native eframe/egui GUI for Network Tunnel. Runs on the main thread; the
//! engine lives on its own thread and the two only exchange `Command`/`Event`
//! messages. No webview, no HTML/CSS/JS.

use crate::engine::{
    self, Command, DialogButtons, DialogChoice, DialogRequest, EngineState, Event, UiSnapshot,
};
use crate::model::{self, AppEntry, Mode, Settings, APP_NAME, APP_VERSION};
use crate::platform::{Platform, RunningApp};
use crate::win::{
    dialog, icon, shell, single,
    tray::{TrayAction, TrayHandle},
    window,
};
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Margin, RichText, Stroke, TextStyle, Vec2,
};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(0x07, 0x12, 0x0D);
const TITLE_BG: Color32 = Color32::from_rgb(0x09, 0x17, 0x11);
const CARD: Color32 = Color32::from_rgb(0x10, 0x25, 0x1B);
const CARD2: Color32 = Color32::from_rgb(0x13, 0x27, 0x1E);
const BORDER: Color32 = Color32::from_rgb(0x1E, 0x3A, 0x2C);
const TEXT: Color32 = Color32::from_rgb(0xE6, 0xF4, 0xEC);
const MUTED: Color32 = Color32::from_rgb(0x8F, 0xA9, 0x9A);
const ACCENT: Color32 = Color32::from_rgb(0x2E, 0xE8, 0x86);
const DANGER: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);

const DEFAULT_W: f32 = 850.0;
const DEFAULT_H: f32 = 690.0;
const MIN_W: f32 = DEFAULT_W / 2.0;
const MIN_H: f32 = DEFAULT_H / 2.0;
const WIDE_CONTENT: f32 = 520.0;
/// Logical size of the invisible resize grip along each window edge and at
/// each corner.
const RESIZE_BORDER: f32 = 6.0;
const RESIZE_CORNER: f32 = 12.0;
const ICON_TEXTURE_SIZE: u32 = 64;
const WINDOW_ICON_SIZE: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    Home,
    Apps,
    Settings,
    About,
}

#[derive(Debug, Clone, Default)]
struct WindowState {
    x: Option<f32>,
    y: Option<f32>,
    width: f32,
    height: f32,
    maximized: bool,
}

impl WindowState {
    fn load(path: &Path) -> WindowState {
        let mut state = WindowState {
            x: None,
            y: None,
            width: DEFAULT_W,
            height: DEFAULT_H,
            maximized: false,
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return state;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return state;
        };
        let num = |k: &str| v.get(k).and_then(|n| n.as_f64()).map(|n| n as f32);
        state.maximized = v
            .get("maximized")
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        if let Some(w) = num("width") {
            if w.is_finite() && w >= MIN_W {
                state.width = w.min(8192.0);
            }
        }
        if let Some(h) = num("height") {
            if h.is_finite() && h >= MIN_H {
                state.height = h.min(8192.0);
            }
        }
        if let (Some(x), Some(y)) = (num("x"), num("y")) {
            if x.is_finite() && y.is_finite() {
                let (w, h) = (state.width.round() as i32, state.height.round() as i32);
                if window::validate_position(x.round() as i32, y.round() as i32, w, h).is_some() {
                    state.x = Some(x);
                    state.y = Some(y);
                }
            }
        }
        state
    }
}

/// Starts the GUI. Blocks until the window closes.
pub fn run(platform: Arc<dyn Platform>, auto_on: bool, in_tray: bool, launch: Option<String>) {
    let win_state = WindowState::load(&platform.data_file("window.json"));
    // Keep the taskbar identity on the branded green app mark in either
    // connection state; the custom title-bar and tray still show live state.
    let icon_rgba = icon::logo_rgba(WINDOW_ICON_SIZE, true);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(window::MAIN_WINDOW_TITLE)
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size([win_state.width, win_state.height])
        .with_min_inner_size([MIN_W, MIN_H])
        .with_icon(egui::IconData {
            rgba: icon_rgba,
            width: WINDOW_ICON_SIZE,
            height: WINDOW_ICON_SIZE,
        });
    if let (Some(x), Some(y)) = (win_state.x, win_state.y) {
        viewport = viewport.with_position([x, y]);
    }
    if win_state.maximized {
        viewport = viewport.with_maximized(true);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: false,
        ..Default::default()
    };
    let platform_for_ui = platform.clone();
    let result = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            Ok(Box::new(App::new(
                cc,
                platform_for_ui,
                auto_on,
                in_tray,
                win_state,
                launch,
            )))
        }),
    );
    if let Err(e) = result {
        platform.app_log(&format!("The window could not be opened: {e}"));
    }
}

fn configure_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut bold = fonts.families[&egui::FontFamily::Proportional].clone();
    if let Some(windows) = std::env::var_os("SystemRoot") {
        let fonts_dir = Path::new(&windows).join("Fonts");
        for (file, name) in [
            ("segoeui.ttf", "Windows UI"),
            ("segoeuib.ttf", "Windows UI Bold"),
        ] {
            if let Ok(bytes) = std::fs::read(fonts_dir.join(file)) {
                fonts
                    .font_data
                    .insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
            }
        }
        if fonts.font_data.contains_key("Windows UI") {
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "Windows UI".into());
        }
        if fonts.font_data.contains_key("Windows UI Bold") {
            bold.insert(0, "Windows UI Bold".into());
        }
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("Heading".into()), bold);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = CARD;
    style.visuals.extreme_bg_color = Color32::from_rgb(0x06, 0x0E, 0x0A);
    style.visuals.faint_bg_color = CARD2;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.selection.bg_fill = Color32::from_rgb(0x16, 0x5E, 0x36);
    style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    let w = &mut style.visuals.widgets;
    w.noninteractive.bg_fill = CARD;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.inactive.bg_fill = CARD2;
    w.inactive.weak_bg_fill = CARD2;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.hovered.bg_fill = Color32::from_rgb(0x1B, 0x3A, 0x2C);
    w.hovered.weak_bg_fill = Color32::from_rgb(0x1B, 0x3A, 0x2C);
    w.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    w.active.bg_fill = Color32::from_rgb(0x22, 0x4A, 0x37);
    w.active.weak_bg_fill = Color32::from_rgb(0x22, 0x4A, 0x37);
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    style.spacing.item_spacing = Vec2::new(8.0, 7.0);
    style.spacing.button_padding = Vec2::new(11.0, 6.0);
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(11.5));
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(20.0));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.5));
    ctx.set_style_of(egui::Theme::Dark, style);
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
}

fn load_icon_texture(ctx: &egui::Context, on: bool) -> egui::TextureHandle {
    let rgba = icon::logo_rgba(ICON_TEXTURE_SIZE, on);
    let image = egui::ColorImage::from_rgba_unmultiplied([ICON_TEXTURE_SIZE as usize; 2], &rgba);
    ctx.load_texture(
        if on { "nt_logo_on" } else { "nt_logo_off" },
        image,
        egui::TextureOptions::LINEAR,
    )
}

fn initial_snapshot(platform: &dyn Platform) -> UiSnapshot {
    let s = Settings::default();
    UiSnapshot {
        state: EngineState::Off,
        on: false,
        status_text: "Disconnected".to_string(),
        sub_text: "Normal internet, no tunnel".to_string(),
        preset: s.preset,
        presets: model::preset_names(),
        cmd: s.cmd,
        proxy: s.proxy,
        mode: s.mode,
        restart_open: s.restart_open,
        auto_connect: s.auto_connect,
        min_tray: s.min_tray,
        exit_tray: s.exit_tray,
        autostart: platform.autostart_enabled(),
        apps: s.apps,
        shortcuts: Default::default(),
        version: APP_VERSION,
        elevation: platform.is_admin(),
    }
}

pub struct App {
    platform: Arc<dyn Platform>,
    cmd_tx: Sender<Command>,
    ui_rx: Receiver<Event>,
    tray: Option<TrayHandle>,
    tray_rx: Receiver<TrayAction>,
    engine_thread: Option<std::thread::JoinHandle<()>>,
    snap: UiSnapshot,
    dialog: Option<DialogRequest>,
    tab: Tab,
    cmd_edit: String,
    proxy_edit: String,
    cmd_focused: bool,
    proxy_focused: bool,
    running_apps: Vec<RunningApp>,
    show_running: bool,
    power_pending: bool,
    app_icons: std::collections::HashMap<String, Option<egui::TextureHandle>>,
    window_visible: bool,
    first_frame: bool,
    show_requested: Arc<AtomicBool>,
    exiting: bool,
    quitting: bool,
    normal_rect: Option<(f32, f32, f32, f32)>,
    last_saved: Option<(i32, i32, i32, i32, bool)>,
    geometry_changed: Option<Instant>,
    initial_window: WindowState,
    icon_texture: Option<egui::TextureHandle>,
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        platform: Arc<dyn Platform>,
        auto_on: bool,
        in_tray: bool,
        initial_window: WindowState,
        launch: Option<String>,
    ) -> Self {
        use raw_window_handle::HasWindowHandle;
        if let Ok(handle) = cc.window_handle() {
            if let Err(error) = window::set_window_identity(handle) {
                platform.app_log(&format!(
                    "Could not set the main window's shell icon: {error}"
                ));
            }
        }
        let (cmd_tx, cmd_rx, ui_tx, ui_rx) = engine::channels();
        let wake_ctx = cc.egui_ctx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());
        let engine_thread = engine::spawn_engine_thread(
            platform.clone(),
            auto_on,
            cmd_tx.clone(),
            cmd_rx,
            ui_tx,
            wake.clone(),
            launch,
        );
        let (tray_tx, tray_rx) = std::sync::mpsc::channel();
        let tray_wake = wake.clone();
        let tray = TrayHandle::start(tray_tx, move || tray_wake());
        let show_window = !in_tray || tray.is_none();
        // A second launch (or the installer's "run now" style relaunch) sends
        // SHOW over the single-instance pipe; the listener only flips a flag
        // and wakes the UI loop, which then shows the window like the tray's
        // "Open App" action.
        let show_requested = Arc::new(AtomicBool::new(false));
        {
            let flag = show_requested.clone();
            let commands = cmd_tx.clone();
            single::spawn_listener(move |request| {
                match request {
                    single::Request::Show => flag.store(true, Ordering::SeqCst),
                    single::Request::Launch(path) => {
                        let _ = commands.send(Command::LaunchApp(path));
                        return;
                    }
                }
                wake();
            });
        }
        let snap = initial_snapshot(platform.as_ref());
        let icon_texture = show_window.then(|| {
            configure_style(&cc.egui_ctx);
            load_icon_texture(&cc.egui_ctx, snap.on)
        });
        App {
            cmd_edit: snap.cmd.clone(),
            proxy_edit: snap.proxy.clone(),
            platform,
            cmd_tx,
            ui_rx,
            tray,
            tray_rx,
            engine_thread: Some(engine_thread),
            snap,
            dialog: None,
            tab: Tab::Home,
            cmd_focused: false,
            proxy_focused: false,
            running_apps: Vec::new(),
            show_running: false,
            power_pending: false,
            app_icons: Default::default(),
            window_visible: show_window,
            first_frame: true,
            show_requested,
            exiting: false,
            quitting: false,
            normal_rect: None,
            last_saved: None,
            geometry_changed: None,
            initial_window,
            icon_texture,
        }
    }

    fn send(&self, cmd: Command) {
        let _ = self.cmd_tx.send(cmd);
    }

    fn sync_edits_from_snapshot(&mut self) {
        if !self.cmd_focused {
            self.cmd_edit = self.snap.cmd.clone();
        }
        if !self.proxy_focused {
            self.proxy_edit = self.snap.proxy.clone();
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        if !self.window_visible {
            self.window_visible = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.window_visible = false;
        self.geometry_changed = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// Turns mouse presses in the outer window border into native resize
    /// drags, since the custom-drawn window has no OS title bar or frame.
    fn handle_window_resize(&self, ctx: &egui::Context) {
        let (maximized, pointer, pressed) = ctx.input(|i| {
            (
                i.viewport().maximized.unwrap_or(false),
                i.pointer.hover_pos(),
                i.pointer.primary_pressed(),
            )
        });
        if maximized {
            return;
        }
        let Some(pos) = pointer else {
            return;
        };
        let Some(direction) = resize_direction(ctx.content_rect(), pos) else {
            return;
        };
        ctx.set_cursor_icon(resize_cursor(direction));
        if pressed {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
        }
    }

    fn begin_quit(&mut self, ctx: &egui::Context) {
        if self.quitting || self.exiting {
            return;
        }
        self.quitting = true;
        self.send(Command::Quit);
        let _ = ctx;
    }

    fn pump_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.ui_rx.try_recv() {
            match ev {
                Event::State(s) => {
                    let icon_changed = s.on != self.snap.on;
                    self.power_pending = false;
                    let on = s.on;
                    if s.apps != self.snap.apps {
                        self.app_icons
                            .retain(|path, _| s.apps.iter().any(|app| &app.path == path));
                    }
                    self.snap = s;
                    self.sync_edits_from_snapshot();
                    if let Some(tray) = &self.tray {
                        let tip = if on {
                            "Network Tunnel - ON"
                        } else {
                            "Network Tunnel - OFF"
                        };
                        tray.set_state(on, tip);
                    }
                    if icon_changed && self.icon_texture.is_some() {
                        self.icon_texture = Some(load_icon_texture(ctx, on));
                    }
                }
                Event::Dialog(d) => {
                    self.power_pending = false;
                    self.dialog = Some(d);
                    self.show_window(ctx);
                }
                Event::DialogClosed(id) => {
                    if self.dialog.as_ref().map(|d| d.id) == Some(id) {
                        self.dialog = None;
                    }
                }
                Event::RunningApps(list) => {
                    self.running_apps = list;
                }
                Event::BackendStopped { .. } => {}
                Event::ShowWindow => self.show_window(ctx),
                Event::OpenSettings => {
                    self.tab = Tab::Settings;
                    self.show_window(ctx);
                }
                Event::Exit => {
                    self.exiting = true;
                    self.save_window(ctx, true);
                    if let Some(tray) = &self.tray {
                        tray.exit();
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        while let Ok(action) = self.tray_rx.try_recv() {
            if self.exiting {
                continue;
            }
            match action {
                TrayAction::Toggle => {
                    if self.dialog.is_some() {
                        self.show_window(ctx);
                    } else {
                        self.send(Command::Toggle);
                    }
                }
                TrayAction::Open => self.show_window(ctx),
                TrayAction::Exit => {
                    if self.dialog.is_some() {
                        self.show_window(ctx);
                    } else {
                        self.begin_quit(ctx);
                    }
                }
            }
        }
    }

    fn save_window(&mut self, ctx: &egui::Context, force: bool) {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let (x, y, w, h) = match self.normal_rect {
            Some((x, y, w, h)) => (
                x.round() as i32,
                y.round() as i32,
                w.round() as i32,
                h.round() as i32,
            ),
            None => (
                self.initial_window.x.unwrap_or(0.0).round() as i32,
                self.initial_window.y.unwrap_or(0.0).round() as i32,
                self.initial_window.width.round() as i32,
                self.initial_window.height.round() as i32,
            ),
        };
        if w < MIN_W as i32 || h < MIN_H as i32 {
            return;
        }
        let key = (x, y, w, h, maximized);
        if !force && self.last_saved == Some(key) {
            return;
        }
        let path = self.platform.data_file("window.json");
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let doc = serde_json::json!({
            "x": key.0, "y": key.1, "width": key.2, "height": key.3, "maximized": key.4
        });
        if let Ok(bytes) = serde_json::to_vec_pretty(&doc) {
            let tmp = path.with_extension("json.tmp");
            match std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &path)) {
                Ok(()) => self.last_saved = Some(key),
                Err(error) => self
                    .platform
                    .app_log(&format!("Could not save window settings: {error}")),
            }
        }
    }

    fn track_window_geometry(&mut self, ctx: &egui::Context) {
        let (maximized, minimized, outer) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.maximized.unwrap_or(false),
                v.minimized.unwrap_or(false),
                v.outer_rect,
            )
        });
        let mut changed =
            self.last_saved.map(|key| key.4) != Some(maximized) && self.geometry_changed.is_none();
        if !maximized && !minimized && self.window_visible {
            if let Some(r) = outer {
                let bounds = (r.min.x, r.min.y, r.width(), r.height());
                if bounds.2 >= MIN_W - 1.0
                    && bounds.3 >= MIN_H - 1.0
                    && self.normal_rect != Some(bounds)
                {
                    self.normal_rect = Some(bounds);
                    changed = true;
                }
            }
        }
        if changed {
            self.geometry_changed = Some(Instant::now());
        }
        if let Some(since) = self.geometry_changed {
            let delay = Duration::from_millis(400);
            if let Some(remaining) = delay.checked_sub(since.elapsed()) {
                ctx.request_repaint_after(remaining);
            } else {
                self.geometry_changed = None;
                self.save_window(ctx, false);
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<String> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path())
                .filter(|path| !path.as_os_str().is_empty())
                .map(|path| path.to_string_lossy().into_owned())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if self.snap.state == EngineState::Off {
            self.send(Command::AddApps(dropped));
            self.tab = Tab::Apps;
        }
    }

    // ------------------------------------------------------------------ drawing

    fn draw_title_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let frame = egui::Frame::new()
            .fill(TITLE_BG)
            .inner_margin(Margin::symmetric(10, 5));
        egui::Panel::top("title_bar")
            .frame(frame)
            .exact_size(34.0)
            .show(ui, |ui| {
                let bar = ui.available_rect_before_wrap();
                let drag = egui::Rect::from_min_max(
                    bar.min,
                    egui::pos2((bar.max.x - 116.0).max(bar.min.x), bar.max.y),
                );
                let resp = ui.interact(
                    drag,
                    ui.scope_id().with("title_drag"),
                    egui::Sense::click_and_drag(),
                );
                if resp.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if resp.double_clicked() {
                    let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                }
                ui.horizontal_centered(|ui| {
                    if let Some(tex) = &self.icon_texture {
                        ui.add(
                            egui::Image::new((tex.id(), Vec2::splat(20.0)))
                                .sense(egui::Sense::hover()),
                        );
                    }
                    ui.add(
                        egui::Label::new(RichText::new(APP_NAME).size(13.0).strong().color(TEXT))
                            .selectable(false),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let close = title_button(ui, '×', "Close");
                        if close.clicked() {
                            if self.snap.exit_tray && self.tray.is_some() {
                                self.save_window(ctx, true);
                                self.hide_window(ctx);
                            } else {
                                self.begin_quit(ctx);
                            }
                        }
                        let max = title_button(ui, '□', "Maximize");
                        if max.clicked() {
                            let m = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!m));
                        }
                        let min = title_button(ui, '−', "Minimize");
                        if min.clicked() {
                            if self.snap.min_tray && self.tray.is_some() {
                                self.save_window(ctx, false);
                                self.hide_window(ctx);
                            } else {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }
                        }
                    });
                });
            });
    }

    fn draw_header(&mut self, ui: &mut egui::Ui) {
        if ui.available_width() < 390.0 {
            ui.label(heading(APP_NAME, 20.0));
            ui.label(
                RichText::new("Bypass blocked apps and sites")
                    .size(12.0)
                    .color(MUTED),
            );
            return;
        }
        ui.horizontal(|ui| {
            swirl(ui, 56.0);
            ui.vertical(|ui| {
                ui.label(heading(APP_NAME, 24.0));
                ui.label(
                    RichText::new("Bypass blocked apps and sites")
                        .size(12.0)
                        .color(MUTED),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let about = ui
                    .add(
                        egui::Button::new("")
                            .corner_radius(14)
                            .min_size(Vec2::splat(28.0)),
                    )
                    .on_hover_text("About");
                line_icon(ui.painter(), about.rect.center(), Mark::Info, TEXT);
                if about.clicked() {
                    self.tab = Tab::About;
                }
                let (badge, _) =
                    ui.allocate_exact_size(Vec2::new(108.0, 25.0), egui::Sense::hover());
                let p = ui.painter();
                p.rect(
                    badge,
                    13,
                    CARD,
                    Stroke::new(1.0_f32, BORDER),
                    egui::StrokeKind::Inside,
                );
                p.circle_filled(
                    badge.left_center() + Vec2::new(15.0, 0.0),
                    3.5,
                    if self.snap.on { ACCENT } else { MUTED },
                );
                p.text(
                    badge.left_center() + Vec2::new(25.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    if self.snap.on {
                        "Connected"
                    } else {
                        "Disconnected"
                    },
                    FontId::proportional(11.0),
                    TEXT,
                );
            });
        });
    }

    fn draw_tabs(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("navigation")
            .exact_size(68.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(6, 17, 12))
                    .inner_margin(Margin::same(6)),
            )
            .show(ui, |ui| {
                ui.add_space(6.0);
                for (tab, title, mark) in [
                    (Tab::Home, "Home", Mark::Home),
                    (Tab::Apps, "Apps", Mark::Apps),
                    (Tab::Settings, "Settings", Mark::Settings),
                    (Tab::About, "About", Mark::Info),
                ] {
                    let selected = self.tab == tab;
                    let resp = ui
                        .add(
                            egui::Button::new("")
                                .fill(if selected {
                                    CARD2
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::NONE)
                                .corner_radius(12)
                                .min_size(Vec2::new(56.0, 60.0)),
                        )
                        .on_hover_text(title);
                    let color = if selected { ACCENT } else { MUTED };
                    line_icon(
                        ui.painter(),
                        resp.rect.center_top() + Vec2::new(0.0, 20.0),
                        mark,
                        color,
                    );
                    ui.painter().text(
                        resp.rect.center_top() + Vec2::new(0.0, 43.0),
                        egui::Align2::CENTER_CENTER,
                        title,
                        FontId::proportional(10.0),
                        color,
                    );
                    if resp.clicked() {
                        if tab == Tab::Apps && !selected {
                            self.send(Command::RefreshShortcuts);
                        }
                        self.tab = tab;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(25.0), egui::Sense::hover());
                    line_icon(
                        ui.painter(),
                        rect.center(),
                        Mark::Activity,
                        if self.snap.on { ACCENT } else { MUTED },
                    );
                });
            });
    }

    fn draw_home_tab(&mut self, ui: &mut egui::Ui, viewport_height: f32) {
        if ui.available_width() < WIDE_CONTENT {
            self.draw_edit_notice(ui);
            self.draw_power(ui, None);
            self.draw_home_fields(ui, None);
            return;
        }

        let top = ui.next_widget_position().y;
        // Reserve the notice's row so connecting does not move either column.
        ui.add_visible(self.snap.state != EngineState::Off, edit_notice());
        let notice_height = ui.next_widget_position().y - top;
        let card_insets = card_frame().total_margin().sum().y;
        let gaps = 3.0 * ui.spacing().item_spacing.y;
        let bottom_padding = 12.0;
        // Allow for egui rounding individual card heights to physical pixels.
        let row_budget = viewport_height - notice_height - bottom_padding - 4.0;
        // The icon row in Add Apps is taller than the other panel contents.
        let panel_height = ((row_budget - gaps) / 4.0 - card_insets).max(76.0);
        let power_height = 4.0 * (panel_height + card_insets) + gaps - card_insets;
        let left = 248.0_f32.max(ui.available_width() * 0.4);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(left, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(left);
                self.draw_power(ui, Some(power_height));
            });
            ui.vertical(|ui| self.draw_home_fields(ui, Some(panel_height)));
        });
        ui.add_space(bottom_padding - ui.spacing().item_spacing.y);
    }

    fn draw_home_fields(&mut self, ui: &mut egui::Ui, panel_height: Option<f32>) {
        if self.snap.mode == Mode::Apps {
            self.draw_add_apps_sized(ui, panel_height);
        } else {
            panel_sized(
                ui,
                Mark::Monitor,
                "Whole PC",
                "All apps that follow Windows network settings",
                panel_height.unwrap_or(66.0),
                |ui| {
                    ui.label(
                        RichText::new("Everything on this PC uses the tunnel. No apps to pick.")
                            .size(11.0)
                            .color(MUTED),
                    );
                },
            );
        }
        self.draw_tunnel_fields(ui, false, panel_height.unwrap_or(66.0));
    }

    fn draw_edit_notice(&self, ui: &mut egui::Ui) {
        if self.snap.state != EngineState::Off {
            ui.add(edit_notice());
        }
    }

    fn draw_power(&mut self, ui: &mut egui::Ui, inner_height: Option<f32>) {
        let on = self.snap.on;
        let ready =
            matches!(self.snap.state, EngineState::Off | EngineState::On) && !self.power_pending;
        let label = if on { "Turn Off" } else { "Turn On" };
        let ring = if on {
            ACCENT
        } else {
            Color32::from_rgb(107, 114, 128)
        };
        card(ui, |ui| {
            ui.set_min_height(inner_height.unwrap_or(220.0));
            ui.vertical_centered(|ui| {
                let controls_height =
                    118.0 + 7.0 + 20.0 + 14.0 + 36.0 + 3.0 * ui.spacing().item_spacing.y;
                ui.add_space(inner_height.map_or(10.0, |height| (height - controls_height) / 2.0));
                let button = ui
                    .add_enabled(
                        ready,
                        egui::Button::new("")
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .min_size(Vec2::splat(118.0)),
                    )
                    .on_hover_text(label);
                let center = button.rect.center();
                let radius = if button.hovered() { 61.0 } else { 58.0 };
                ui.painter().circle_stroke(
                    center,
                    radius,
                    Stroke::new(1.0_f32, ring.gamma_multiply(0.55)),
                );
                ui.painter()
                    .circle_stroke(center, radius - 9.0, Stroke::new(3.0_f32, ring));
                let points = (0..=24)
                    .map(|i| {
                        let theta = (-42.0_f32 + i as f32 * (264.0 / 24.0)).to_radians();
                        center + Vec2::new(theta.cos(), theta.sin()) * 15.0
                    })
                    .collect();
                ui.painter()
                    .add(egui::Shape::line(points, Stroke::new(3.0_f32, ring)));
                ui.painter().line_segment(
                    [center - Vec2::new(0.0, 21.0), center - Vec2::new(0.0, 1.0)],
                    Stroke::new(3.0_f32, ring),
                );
                ui.add_space(7.0);
                ui.label(heading(
                    if ready {
                        if on {
                            "Connected"
                        } else {
                            "Disconnected"
                        }
                    } else {
                        "Working…"
                    },
                    16.0,
                ));
                ui.add(
                    egui::Label::new(RichText::new(&self.snap.sub_text).size(11.0).color(MUTED))
                        .truncate(),
                )
                .on_hover_text(&self.snap.sub_text);
                let text = ui.add_enabled(
                    ready,
                    egui::Button::new(heading(label, 12.0))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(2.0_f32, ring))
                        .corner_radius(18)
                        .min_size(Vec2::new(190.0, 36.0)),
                );
                if button.clicked() || text.clicked() {
                    self.commit_fields();
                    self.power_pending = true;
                    self.send(Command::Toggle);
                }
            });
        });
    }

    fn commit_fields(&mut self) {
        if self.snap.state != EngineState::Off {
            return;
        }
        if self.cmd_edit != self.snap.cmd {
            self.send(Command::SetCmd(self.cmd_edit.clone()));
        }
        if self.proxy_edit != self.snap.proxy {
            self.send(Command::SetProxy(self.proxy_edit.clone()));
        }
    }

    fn draw_tunnel_fields(&mut self, ui: &mut egui::Ui, include_proxy: bool, min_height: f32) {
        let enabled = self.snap.state == EngineState::Off;
        panel_sized(
            ui,
            Mark::Filter,
            "What to Tunnel",
            "The whole PC, or only your chosen apps",
            min_height,
            |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    egui::ComboBox::from_id_salt("scope")
                        .width(ui.available_width())
                        .selected_text(if self.snap.mode == Mode::Whole {
                            "Whole PC"
                        } else {
                            "Only the apps I choose"
                        })
                        .show_ui(ui, |ui| {
                            for (mode, label) in [
                                (Mode::Whole, "Whole PC"),
                                (Mode::Apps, "Only the apps I choose"),
                            ] {
                                if ui.selectable_label(self.snap.mode == mode, label).clicked() {
                                    self.send(Command::SetMode(mode));
                                }
                            }
                        });
                });
            },
        );
        panel_sized(
            ui,
            Mark::Settings,
            "Tool",
            "The program that creates the tunnel",
            min_height,
            |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    egui::ComboBox::from_id_salt("preset")
                        .width(ui.available_width())
                        .selected_text(&self.snap.preset)
                        .show_ui(ui, |ui| {
                            for name in &self.snap.presets {
                                if ui
                                    .selectable_label(self.snap.preset == *name, name)
                                    .clicked()
                                {
                                    self.send(Command::SetPreset(name.clone()));
                                }
                            }
                        });
                });
            },
        );
        panel_sized(
            ui,
            Mark::Terminal,
            "Start Command",
            "Command that starts the tool",
            min_height,
            |ui| {
                let response = input(ui, &mut self.cmd_edit, enabled, "Start command");
                self.cmd_focused = response.has_focus();
                if response.lost_focus() && self.cmd_edit != self.snap.cmd {
                    self.send(Command::SetCmd(self.cmd_edit.clone()));
                }
            },
        );
        if include_proxy {
            panel_sized(
                ui,
                Mark::Globe,
                "Proxy Address",
                "Where the tool listens",
                min_height,
                |ui| {
                    let response = input(ui, &mut self.proxy_edit, enabled, "Proxy address");
                    self.proxy_focused = response.has_focus();
                    if response.lost_focus() && self.proxy_edit != self.snap.proxy {
                        self.send(Command::SetProxy(self.proxy_edit.clone()));
                    }
                },
            );
        }
    }

    fn draw_add_apps(&mut self, ui: &mut egui::Ui) {
        self.draw_add_apps_sized(ui, None);
    }

    fn draw_add_apps_sized(&mut self, ui: &mut egui::Ui, min_height: Option<f32>) {
        let mut draw = |ui: &mut egui::Ui| {
            if self.tab == Tab::Apps {
                ui.label(
                    RichText::new("Choose the apps that should use the tunnel")
                        .size(10.0)
                        .color(MUTED),
                );
            }
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for app in &self.snap.apps {
                        let texture = self.app_icons.entry(app.path.clone()).or_insert_with(|| {
                            icon::path_icon_rgba(&app.path, 24).map(|rgba| {
                                ui.ctx().load_texture(
                                    &app.path,
                                    egui::ColorImage::from_rgba_unmultiplied([24, 24], &rgba),
                                    egui::TextureOptions::LINEAR,
                                )
                            })
                        });
                        let button = match texture {
                            Some(texture) => egui::Button::image((texture.id(), Vec2::splat(24.0))),
                            None => egui::Button::new("▣"),
                        };
                        if ui
                            .add(button.min_size(Vec2::new(44.0, 40.0)))
                            .on_hover_text(&app.label)
                            .clicked()
                        {
                            self.tab = Tab::Apps;
                        }
                    }
                    if ui
                        .add_enabled(
                            self.snap.state == EngineState::Off,
                            egui::Button::new("+").min_size(Vec2::new(44.0, 40.0)),
                        )
                        .on_hover_text("Add an app")
                        .clicked()
                    {
                        if let Some(path) = dialog::pick_executable() {
                            self.send(Command::AddApps(vec![path]));
                        }
                    }
                });
            });
        };
        if let Some(height) = min_height {
            panel_sized(
                ui,
                Mark::Apps,
                "Add Apps",
                "Pick which programs use the tunnel. You can also drop .exe files here.",
                height,
                &mut draw,
            );
        } else {
            panel(
                ui,
                Mark::Apps,
                "Add Apps",
                "Pick which programs use the tunnel. You can also drop .exe files here.",
                draw,
            );
        }
    }

    fn draw_apps_tab(&mut self, ui: &mut egui::Ui) {
        self.draw_add_apps(ui);
        let snap = self.snap.clone();
        let can_edit = snap.state == EngineState::Off;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_edit, egui::Button::new("Add an app that is open now…"))
                .clicked()
            {
                self.show_running = !self.show_running;
                if self.show_running {
                    self.send(Command::RefreshRunningApps);
                }
            }
        });
        if !can_edit {
            ui.label(
                RichText::new("Turn the tunnel off to add or remove apps.")
                    .size(11.5)
                    .color(MUTED),
            );
        }
        if self.show_running {
            egui::Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .corner_radius(8)
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Running apps").strong().size(13.0));
                        ui.label(
                            RichText::new("click one to add it").size(11.0).color(MUTED),
                        );
                    });
                    if self.running_apps.is_empty() {
                        ui.label(
                            RichText::new("No running apps with a window were found. Use Browse... or drag an .exe here.")
                                .size(12.0)
                                .color(MUTED),
                        );
                    } else {
                        let apps = self.running_apps.clone();
                        let mut picked: Option<String> = None;
                        egui::ScrollArea::vertical()
                            .max_height(150.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for a in apps {
                                    let text = format!("{}  —  {}", a.label, a.path);
                                    if ui
                                        .add_enabled(
                                            can_edit,
                                            egui::Button::new(
                                                RichText::new(text).size(12.0),
                                            )
                                            .fill(CARD2),
                                        )
                                        .clicked()
                                    {
                                        picked = Some(a.path);
                                    }
                                }
                            });
                        if let Some(p) = picked {
                            self.send(Command::AddApps(vec![p]));
                            self.show_running = false;
                        }
                    }
                });
        }
        ui.add_space(6.0);
        if snap.apps.is_empty() {
            ui.add_space(18.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("No apps yet. Press + or drop an .exe file above.")
                        .size(12.0)
                        .color(MUTED),
                );
            });
        } else {
            let apps = snap.apps.clone();
            let mut remove: Option<String> = None;
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for a in &apps {
                        egui::Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(ui.available_width(), 34.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled(
                                                can_edit,
                                                egui::Button::new(
                                                    RichText::new("×").size(12.0).color(DANGER),
                                                ),
                                            )
                                            .on_hover_text(format!("Remove {}", a.label))
                                            .clicked()
                                        {
                                            remove = Some(a.path.clone());
                                        }
                                        if let Some(&exists) = snap.shortcuts.get(&a.path) {
                                            let label = if exists {
                                                "Delete shortcut"
                                            } else {
                                                "Create shortcut"
                                            };
                                            if ui.button(label).clicked() {
                                                self.send(if exists {
                                                    Command::DeleteShortcut(a.path.clone())
                                                } else {
                                                    Command::CreateShortcut(a.path.clone())
                                                });
                                            }
                                        }
                                        ui.vertical(|ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(app_title(a))
                                                        .strong()
                                                        .size(13.5)
                                                        .color(TEXT),
                                                )
                                                .truncate(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&a.path).size(11.0).color(MUTED),
                                                )
                                                .truncate(),
                                            );
                                        });
                                    },
                                );
                            });
                        ui.add_space(4.0);
                    }
                });
            if let Some(path) = remove {
                self.send(Command::RemoveApp(path));
            }
        }
        self.restart_option(ui);
    }

    fn draw_settings_tab(&mut self, ui: &mut egui::Ui) {
        self.draw_edit_notice(ui);
        if ui.available_width() < WIDE_CONTENT {
            self.draw_tunnel_fields(ui, true, 66.0);
            self.draw_preferences(ui, None);
        } else {
            let available_height =
                (ui.available_height() + (if self.snap.on { 18.0 } else { 0.0 }) - 28.0).max(0.0);
            let item_spacing = ui.spacing().item_spacing.y;
            let left_height = expanded_panel_height(available_height, item_spacing, 4);
            let preference_height = expanded_item_height(available_height, item_spacing, 5);
            ui.columns(2, |columns| {
                self.draw_tunnel_fields(&mut columns[0], true, left_height);
                self.draw_preferences(&mut columns[1], Some(preference_height));
            });
        }
    }

    fn draw_preferences(&self, ui: &mut egui::Ui, preferred_height: Option<f32>) {
        let s = &self.snap;
        let preference_height = preferred_height.unwrap_or(54.0);
        for (title, sub, checked, command) in [
            (
                "Start with Windows",
                "Open in the tray when I sign in",
                s.autostart,
                Command::SetAutostart(!s.autostart),
            ),
            (
                "Auto connect on startup",
                "Turn the tunnel on when the app opens",
                s.auto_connect,
                Command::SetAutoConnect(!s.auto_connect),
            ),
            (
                "Minimize to tray",
                "Hide from the taskbar when minimized",
                s.min_tray,
                Command::SetMinTray(!s.min_tray),
            ),
            (
                "Exit to tray",
                "The close button keeps the app running",
                s.exit_tray,
                Command::SetExitTray(!s.exit_tray),
            ),
        ] {
            if preference_sized(ui, title, sub, checked, preference_height) {
                self.send(command);
            }
        }
        if preference_sized(
            ui,
            "Restart apps on connect",
            "Also restart chosen apps that are already open",
            s.restart_open,
            preference_height,
        ) {
            self.send(Command::SetRestartOpen(!s.restart_open));
        }
    }

    fn restart_option(&self, ui: &mut egui::Ui) {
        if preference(
            ui,
            "Restart apps on connect",
            "Also restart chosen apps that are already open",
            self.snap.restart_open,
        ) {
            self.send(Command::SetRestartOpen(!self.snap.restart_open));
        }
    }

    fn draw_about_tab(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(heading(APP_NAME, 13.0));
                ui.label(heading(format!("version {APP_VERSION}"), 13.0).color(ACCENT));
            });
            ui.label(
                RichText::new(format!(
                    "Built-in tools: GreenTunnel {}, ByeDPI {}, GoodbyeDPI {}.",
                    model::GT_COMPAT_VERSION,
                    model::BYEDPI_VERSION,
                    model::GOODBYEDPI_VERSION,
                ))
                .size(11.0)
                .color(MUTED),
            );
            if ui
                .link(
                    RichText::new("View source on GitHub")
                        .size(12.0)
                        .color(ACCENT),
                )
                .on_hover_text("Open Network Tunnel GitHub repository in the default browser")
                .clicked()
            {
                shell::open_url("https://github.com/Blu-55/Network-Tunnel");
            }
            ui.label(heading("How it works", 13.0));
            for paragraph in [
                "Network Tunnel runs a tunnel tool that helps you reach blocked apps and sites. GreenTunnel, ByeDPI and GoodbyeDPI are built in, so there is nothing else to install.",
                "Choose the whole PC or only certain apps, then press Turn On. Press Turn Off to go back to your normal internet.",
            ] {
                ui.add(egui::Label::new(RichText::new(paragraph).size(12.0).color(MUTED)).wrap());
            }
            ui.label(
                RichText::new("Made for the owner’s needs with AI assistance.")
                    .size(12.0)
                    .color(ACCENT),
            );
        });
    }

    fn draw_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dialog.clone() else {
            return;
        };
        let buttons: &[(&str, DialogChoice)] = match d.buttons {
            DialogButtons::Ok => &[("OK", DialogChoice::Ok)],
            DialogButtons::RestartCancel => &[
                ("Restart", DialogChoice::Yes),
                ("Cancel", DialogChoice::Cancel),
            ],
            DialogButtons::YesNo => &[("Yes", DialogChoice::Yes), ("No", DialogChoice::No)],
            DialogButtons::YesNoCancel => &[
                ("Yes", DialogChoice::Yes),
                ("No", DialogChoice::No),
                ("Cancel", DialogChoice::Cancel),
            ],
            DialogButtons::PortActions => &[
                ("Auto switch", DialogChoice::Yes),
                ("Open settings", DialogChoice::No),
                ("Close", DialogChoice::Cancel),
            ],
            DialogButtons::PortNoSwitch => &[
                ("Open settings", DialogChoice::No),
                ("Close", DialogChoice::Cancel),
            ],
        };
        let id = egui::Id::unique(("dialog", d.id));
        let mut choice = None;
        egui::Modal::new(id)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(11, 31, 22))
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(12)
                    .inner_margin(16),
            )
            .show(ctx, |ui| {
                ui.set_width(368.0_f32.min(ctx.content_rect().width() - 60.0));
                ui.horizontal(|ui| {
                    swirl(ui, 20.0);
                    ui.label(RichText::new(APP_NAME).size(13.0).strong());
                });
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 110.0).clamp(40.0, 300.0))
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&d.message).size(12.0)).wrap());
                    });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (index, &(label, value)) in buttons.iter().enumerate().rev() {
                        let response = dialog_button(ui, label, index == 0);
                        if index == 0
                            && ctx.data_mut(|data| {
                                let key = egui::Id::unique("focused_dialog");
                                let previous = data.get_temp::<u64>(key);
                                data.insert_temp(key, d.id);
                                previous != Some(d.id)
                            })
                        {
                            response.request_focus();
                        }
                        if response.clicked() {
                            choice = Some(value);
                        }
                    }
                });
            });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            choice = buttons.last().map(|&(_, value)| value);
        }
        if let Some(c) = choice {
            let id = d.id;
            self.dialog = None;
            self.send(Command::Answer {
                request_id: id,
                choice: c,
            });
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.first_frame) && !self.window_visible {
            // eframe shows the native window after the first paint. Apply
            // tray startup visibility after that paint, through its command queue.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.pump_events(ctx);
        if self.show_requested.swap(false, Ordering::SeqCst) && !self.exiting {
            self.show_window(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.exiting {
                self.save_window(ctx, true);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.snap.exit_tray && self.tray.is_some() && !self.quitting {
                    self.save_window(ctx, true);
                    self.hide_window(ctx);
                } else {
                    self.begin_quit(ctx);
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        if !self.window_visible || ctx.input(|i| i.viewport().minimized == Some(true)) {
            return;
        }
        if self.icon_texture.is_none() {
            // Tray startup defers these assets. Egui installs font definitions
            // on the next pass, before the named heading font is used.
            configure_style(ctx);
            self.icon_texture = Some(load_icon_texture(ctx, self.snap.on));
            ctx.request_repaint();
            return;
        }
        self.handle_dropped_files(ctx);
        self.track_window_geometry(ctx);
        self.draw_title_bar(ui);
        self.draw_tabs(ui);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(20, 12)),
            )
            .show(ui, |ui| {
                backdrop(ui);
                self.draw_header(ui);
                ui.add_space(7.0);
                let scroll_height = (ui.available_height() - 20.0).max(0.0);
                egui::ScrollArea::vertical()
                    .id_salt(self.tab)
                    .max_height(scroll_height)
                    .auto_shrink([false, false])
                    .show_viewport(ui, |ui, viewport| match self.tab {
                        Tab::Home => self.draw_home_tab(ui, viewport.height()),
                        Tab::Apps => self.draw_apps_tab(ui),
                        Tab::Settings => self.draw_settings_tab(ui),
                        Tab::About => self.draw_about_tab(ui),
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(if self.snap.on {
                            "Ready to tunnel!"
                        } else {
                            "Tunnel is off"
                        })
                        .size(11.0)
                        .color(if self.snap.on { ACCENT } else { MUTED }),
                    );
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(15.0), egui::Sense::hover());
                    line_icon(ui.painter(), rect.center(), Mark::Check, ACCENT);
                });
            });
        self.draw_dialog(ctx);
        self.handle_window_resize(ctx);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(tray) = &self.tray {
            tray.exit();
        }
        if !self.exiting {
            let _ = self.cmd_tx.send(Command::UiClosed);
        }
        // A dropped window cannot answer a disconnect prompt. The owner
        // restores proxy state and stops the backend without waiting for UI.
        if let Some(handle) = self.engine_thread.take() {
            let _ = handle.join();
        }
    }
}

// ------------------------------------------------------------------- widgets

fn edit_notice() -> egui::Label {
    egui::Label::new(
        RichText::new("Turn the tunnel off to edit the tunnel settings.")
            .size(11.5)
            .color(MUTED),
    )
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
        .inner_margin(Margin::same(12))
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add(ui);
    });
}

fn panel(ui: &mut egui::Ui, icon: Mark, title: &str, tip: &str, add: impl FnOnce(&mut egui::Ui)) {
    panel_sized(ui, icon, title, tip, 66.0, add);
}

fn expanded_panel_height(available_height: f32, item_spacing: f32, count: usize) -> f32 {
    // panel_sized's height is its inner content height; the card adds 24px
    // of vertical padding and a border.
    (expanded_item_height(available_height, item_spacing, count) - 25.0).max(66.0)
}

fn expanded_item_height(available_height: f32, item_spacing: f32, count: usize) -> f32 {
    let count = count.max(1) as f32;
    let gaps = item_spacing * (count - 1.0);
    ((available_height - gaps) / count).clamp(54.0, 220.0)
}

fn panel_sized(
    ui: &mut egui::Ui,
    icon: Mark,
    title: &str,
    tip: &str,
    min_height: f32,
    add: impl FnOnce(&mut egui::Ui),
) {
    card(ui, |ui| {
        ui.set_min_height(min_height.max(66.0));
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::hover());
            line_icon(ui.painter(), rect.center(), icon, ACCENT);
            ui.label(heading(title, 12.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                line_icon(ui.painter(), rect.center(), Mark::Info, MUTED);
                response.on_hover_text(tip);
            });
        });
        ui.add_space(3.0);
        add(ui);
    });
}

fn preference(ui: &mut egui::Ui, title: &str, sub: &str, checked: bool) -> bool {
    preference_sized(ui, title, sub, checked, 54.0)
}

fn preference_sized(
    ui: &mut egui::Ui,
    title: &str,
    sub: &str,
    checked: bool,
    min_height: f32,
) -> bool {
    let width = ui.available_width();
    let text_width = (width - 54.0).max(1.0);
    let painter = ui.painter();
    let heading = painter.layout(
        title.to_owned(),
        FontId::new(13.0, egui::FontFamily::Name("Heading".into())),
        TEXT,
        text_width,
    );
    let subtitle = painter.layout(
        sub.to_owned(),
        FontId::proportional(12.0),
        MUTED,
        text_width,
    );
    let text_height = heading.size().y + 3.0 + subtitle.size().y;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, (text_height + 16.0).max(min_height)),
        egui::Sense::click(),
    );
    let toggled = response.clicked();
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::CheckBox,
            response.enabled(),
            checked ^ toggled,
            title,
        )
    });
    let (fill, border) = if response.hovered() || response.has_focus() {
        (CARD2, ACCENT)
    } else if checked {
        (CARD, ACCENT.gamma_multiply(0.45))
    } else {
        (CARD, BORDER)
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        12,
        fill,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let text_at = egui::pos2(rect.left() + 12.0, rect.center().y - text_height / 2.0);
    let subtitle_at = text_at + Vec2::new(0.0, heading.size().y + 3.0);
    painter.galley(text_at, heading, TEXT);
    painter.galley(subtitle_at, subtitle, MUTED);

    let center = rect.right_center() - Vec2::new(22.0, 0.0);
    let checkbox = egui::Rect::from_center_size(center, Vec2::splat(20.0));
    painter.rect(
        checkbox,
        4,
        if checked { ACCENT } else { BG },
        Stroke::new(1.0_f32, if checked { ACCENT } else { MUTED }),
        egui::StrokeKind::Inside,
    );
    if checked {
        painter.add(egui::Shape::line(
            vec![
                center + Vec2::new(-4.0, 0.0),
                center + Vec2::new(-1.0, 3.0),
                center + Vec2::new(5.0, -4.0),
            ],
            Stroke::new(2.0_f32, BG),
        ));
    }
    toggled
}

fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, egui::FontFamily::Name("Heading".into())))
}

/// Maps a pointer position in logical window coordinates to a native resize
/// direction when it falls on the invisible outer border or a corner.
fn resize_direction(rect: egui::Rect, pos: egui::Pos2) -> Option<egui::viewport::ResizeDirection> {
    use egui::viewport::ResizeDirection::{
        East, North, NorthEast, NorthWest, South, SouthEast, SouthWest, West,
    };
    if !rect.contains(pos) {
        return None;
    }
    let left = pos.x - rect.left();
    let right = rect.right() - pos.x;
    let top = pos.y - rect.top();
    let bottom = rect.bottom() - pos.y;
    if left <= RESIZE_CORNER && top <= RESIZE_CORNER {
        Some(NorthWest)
    } else if right <= RESIZE_CORNER && top <= RESIZE_CORNER {
        Some(NorthEast)
    } else if left <= RESIZE_CORNER && bottom <= RESIZE_CORNER {
        Some(SouthWest)
    } else if right <= RESIZE_CORNER && bottom <= RESIZE_CORNER {
        Some(SouthEast)
    } else if top <= RESIZE_BORDER {
        Some(North)
    } else if bottom <= RESIZE_BORDER {
        Some(South)
    } else if left <= RESIZE_BORDER {
        Some(West)
    } else if right <= RESIZE_BORDER {
        Some(East)
    } else {
        None
    }
}

fn resize_cursor(direction: egui::viewport::ResizeDirection) -> egui::CursorIcon {
    use egui::viewport::ResizeDirection::{
        East, North, NorthEast, NorthWest, South, SouthEast, SouthWest, West,
    };
    use egui::CursorIcon;
    match direction {
        North | South => CursorIcon::ResizeVertical,
        East | West => CursorIcon::ResizeHorizontal,
        NorthEast | SouthWest => CursorIcon::ResizeNeSw,
        NorthWest | SouthEast => CursorIcon::ResizeNwSe,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_window_bounds_restore_and_invalid_sizes_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window.json");
        std::fs::write(&path, r#"{"width": 1110, "height": 760}"#).unwrap();
        let state = WindowState::load(&path);
        assert_eq!((state.width, state.height), (1110.0, 760.0));
        assert!(!state.maximized);
        std::fs::write(&path, r#"{"width": 100, "height": 100}"#).unwrap();
        let state = WindowState::load(&path);
        assert_eq!((state.width, state.height), (DEFAULT_W, DEFAULT_H));
    }

    #[test]
    fn resize_targets_edges_and_corners() {
        use egui::viewport::ResizeDirection::*;
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), Vec2::new(800.0, 600.0));
        assert_eq!(resize_direction(rect, rect.center()), None);
        assert_eq!(resize_direction(rect, egui::pos2(20.0, 300.0)), None);
        assert_eq!(resize_direction(rect, egui::pos2(12.0, 300.0)), Some(West));
        assert_eq!(resize_direction(rect, egui::pos2(808.0, 300.0)), Some(East));
        assert_eq!(resize_direction(rect, egui::pos2(400.0, 22.0)), Some(North));
        assert_eq!(
            resize_direction(rect, egui::pos2(400.0, 618.0)),
            Some(South)
        );
        assert_eq!(
            resize_direction(rect, egui::pos2(14.0, 24.0)),
            Some(NorthWest)
        );
        assert_eq!(
            resize_direction(rect, egui::pos2(806.0, 24.0)),
            Some(NorthEast)
        );
        assert_eq!(
            resize_direction(rect, egui::pos2(14.0, 616.0)),
            Some(SouthWest)
        );
        assert_eq!(
            resize_direction(rect, egui::pos2(806.0, 616.0)),
            Some(SouthEast)
        );
        assert_eq!(resize_direction(rect, egui::pos2(9.0, 300.0)), None);
        assert_eq!(resize_cursor(NorthEast), egui::CursorIcon::ResizeNeSw);
        assert_eq!(resize_cursor(SouthWest), egui::CursorIcon::ResizeNeSw);
        assert_eq!(resize_cursor(NorthWest), egui::CursorIcon::ResizeNwSe);
        assert_eq!(resize_cursor(SouthEast), egui::CursorIcon::ResizeNwSe);
    }

    #[test]
    fn preference_card_clicks_toggle_once_from_text_padding_and_checkbox() {
        let ctx = egui::Context::default();
        configure_style(&ctx);
        let mut checked = false;
        let mut toggles = 0;
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(300.0, 150.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    if preference(ui, "Minimize to tray", "Hide from the taskbar", checked) {
                        checked = !checked;
                        toggles += 1;
                    }
                });
            });
            output.textures_delta.clear();
        };
        frame(vec![]);
        for pos in [
            egui::pos2(45.0, 28.0),
            egui::pos2(143.0, 57.0),
            egui::pos2(270.0, 35.0),
        ] {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            frame(vec![button(false)]);
        }
        assert_eq!(toggles, 3);
        assert!(checked);
    }
}

fn input(ui: &mut egui::Ui, text: &mut String, enabled: bool, label: &str) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::TextEdit::singleline(text)
            .desired_width(ui.available_width())
            .font(FontId::proportional(11.0))
            .min_size(Vec2::new(0.0, 25.0)),
    )
    .on_hover_text(label)
}

fn swirl(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let center = rect.center();
    for arm in 0..3 {
        let angle = (arm as f32 * 120.0).to_radians();
        let point = |x: f32, y: f32| {
            center
                + Vec2::new(
                    x * angle.cos() - y * angle.sin(),
                    x * angle.sin() + y * angle.cos(),
                ) * (size / 48.0)
        };
        let stroke = Stroke::new(size * 6.5 / 48.0, ACCENT);
        for points in [
            [
                point(0.0, -19.0),
                point(11.0, -19.0),
                point(19.0, -11.0),
                point(19.0, -1.0),
            ],
            [
                point(19.0, -1.0),
                point(16.0, -8.0),
                point(8.0, -11.0),
                point(1.0, -8.0),
            ],
        ] {
            ui.painter()
                .add(egui::epaint::CubicBezierShape::from_points_stroke(
                    points,
                    false,
                    Color32::TRANSPARENT,
                    stroke,
                ));
        }
    }
}

fn backdrop(ui: &egui::Ui) {
    let bounds = ui.max_rect().expand2(Vec2::new(20.0, 12.0));
    let painter = ui.painter();
    for level in 0..5 {
        let y = bounds.bottom() - 65.0 + 7.0 * level as f32;
        let position =
            |x: f32, offset: f32| egui::pos2(bounds.left() + x * bounds.width(), y + offset);
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [
                position(0.0, 0.0),
                position(0.3, -66.0),
                position(0.45, 103.0),
                position(1.0, -32.0),
            ],
            false,
            Color32::TRANSPARENT,
            Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.16 - 0.018 * level as f32)),
        ));
    }
    let origin = bounds.right_top() - Vec2::new(430.0, -7.0);
    for (cx, cy, w, h) in [
        (87.0, 17.0, 51.0, 15.0),
        (114.0, 67.0, 23.0, 26.0),
        (196.0, 16.0, 24.0, 13.0),
        (210.0, 55.0, 22.0, 27.0),
        (298.0, 22.0, 86.0, 21.0),
        (292.0, 53.0, 39.0, 13.0),
        (382.0, 78.0, 32.0, 13.0),
    ] {
        for x in ((cx - w) as i32..(cx + w) as i32).step_by(5) {
            for y in ((cy - h) as i32..(cy + h) as i32).step_by(5) {
                let dx = (x as f32 - cx) / w;
                let dy = (y as f32 - cy) / h;
                if dx * dx + dy * dy < 1.0 {
                    painter.circle_filled(
                        origin + Vec2::new(x as f32, y as f32),
                        0.85,
                        ACCENT.gamma_multiply(0.25),
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Mark {
    Home,
    Apps,
    Settings,
    Info,
    Activity,
    Monitor,
    Filter,
    Terminal,
    Globe,
    Check,
}

fn line_icon(p: &egui::Painter, center: egui::Pos2, mark: Mark, color: Color32) {
    let stroke = Stroke::new(1.35_f32, color);
    let pos = |x, y| center + Vec2::new(x, y);
    let trace = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| pos(x, y)).collect(),
            stroke,
        ));
    };
    let frame = |at, width, height| {
        p.rect_stroke(
            egui::Rect::from_center_size(at, Vec2::new(width, height)),
            1,
            stroke,
            egui::StrokeKind::Inside,
        );
    };
    match mark {
        Mark::Home => trace(&[
            (-7.0, -1.0),
            (0.0, -7.0),
            (7.0, -1.0),
            (7.0, 7.0),
            (2.0, 7.0),
            (2.0, 1.0),
            (-2.0, 1.0),
            (-2.0, 7.0),
            (-7.0, 7.0),
            (-7.0, -1.0),
        ]),
        Mark::Apps => {
            for (x, y) in [(-4.0, -4.0), (4.0, -4.0), (-4.0, 4.0), (4.0, 4.0)] {
                frame(pos(x, y), 6.0, 6.0);
            }
        }
        Mark::Settings => {
            let mut gear = Vec::new();
            for i in 0..=32 {
                let theta = i as f32 * std::f32::consts::TAU / 32.0;
                let radius = if i % 4 < 2 { 8.0 } else { 6.2 };
                gear.push(pos(radius * theta.cos(), radius * theta.sin()));
            }
            p.add(egui::Shape::line(gear, stroke));
            p.circle_stroke(center, 2.7, stroke);
        }
        Mark::Info => {
            p.circle_stroke(center, 6.2, stroke);
            p.circle_filled(pos(0.0, -2.8), 0.85, color);
            trace(&[(0.0, -0.2), (0.0, 3.0)]);
        }
        Mark::Activity => trace(&[
            (-9.0, 0.0),
            (-5.0, 0.0),
            (-3.0, -7.0),
            (1.0, 8.0),
            (4.0, 0.0),
            (9.0, 0.0),
        ]),
        Mark::Monitor => {
            frame(pos(0.0, -2.0), 16.0, 11.0);
            trace(&[(0.0, 3.5), (0.0, 7.0)]);
            trace(&[(-4.0, 7.0), (4.0, 7.0)]);
        }
        Mark::Filter => trace(&[
            (-8.0, -7.0),
            (8.0, -7.0),
            (2.0, 0.0),
            (2.0, 5.0),
            (-2.0, 7.0),
            (-2.0, 0.0),
            (-8.0, -7.0),
        ]),
        Mark::Terminal => {
            trace(&[(-7.0, -5.0), (-2.0, 0.0), (-7.0, 5.0)]);
            trace(&[(1.0, 5.0), (7.0, 5.0)]);
        }
        Mark::Globe => {
            p.circle_stroke(center, 7.0, stroke);
            p.add(egui::Shape::ellipse_stroke(
                center,
                Vec2::new(3.3, 7.0),
                stroke,
            ));
            trace(&[(-6.5, 0.0), (6.5, 0.0)]);
        }
        Mark::Check => {
            p.circle_stroke(center, 6.0, stroke);
            trace(&[(-2.8, 0.0), (-0.8, 2.0), (2.9, -2.2)]);
        }
    }
}

fn title_button(ui: &mut egui::Ui, glyph: char, tip: &str) -> egui::Response {
    let response = ui
        .add(
            egui::Button::new("")
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::NONE)
                .min_size(Vec2::new(32.0, 24.0)),
        )
        .on_hover_text(tip);
    let close = glyph == '×';
    let pressed = response.is_pointer_button_down_on();
    let hovered = response.hovered() || pressed;
    let (fill, border, glyph_color) = if pressed {
        if close {
            (Color32::from_rgb(0xB3, 0x28, 0x28), DANGER, Color32::WHITE)
        } else {
            (Color32::from_rgb(0x22, 0x4A, 0x37), ACCENT, Color32::WHITE)
        }
    } else if hovered {
        if close {
            (Color32::from_rgb(0xC4, 0x2B, 0x2B), DANGER, Color32::WHITE)
        } else {
            (Color32::from_rgb(0x1B, 0x3A, 0x2C), ACCENT, ACCENT)
        }
    } else {
        (Color32::TRANSPARENT, Color32::TRANSPARENT, TEXT)
    };
    if hovered {
        ui.painter().rect(
            response.rect,
            5,
            fill,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
    }
    let center = response.rect.center();
    let stroke = Stroke::new(1.0_f32, glyph_color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        ui.painter().line_segment(
            [center + Vec2::new(a.0, a.1), center + Vec2::new(b.0, b.1)],
            stroke,
        );
    };
    match glyph {
        '×' => {
            line((-4.0, -4.0), (4.0, 4.0));
            line((4.0, -4.0), (-4.0, 4.0));
        }
        '□' => {
            ui.painter().rect_stroke(
                egui::Rect::from_center_size(center, Vec2::splat(8.0)),
                0,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        _ => line((-5.0, 0.0), (5.0, 0.0)),
    }
    response
}

fn dialog_button(ui: &mut egui::Ui, label: &str, primary: bool) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(13.5)
                .strong()
                .color(Color32::WHITE),
        )
        .fill(if primary { ACCENT } else { CARD2 })
        .stroke(if primary {
            Stroke::new(1.0_f32, ACCENT)
        } else {
            Stroke::new(1.0_f32, BORDER)
        })
        .corner_radius(16)
        .min_size(Vec2::new(76.0, 32.0)),
    )
}

fn app_title(a: &AppEntry) -> String {
    if a.label.trim().is_empty() {
        a.name.clone()
    } else {
        a.label.clone()
    }
}
