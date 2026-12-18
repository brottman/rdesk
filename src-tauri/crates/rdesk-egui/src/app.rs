//! Native egui UI for the pure-Rust rDesk app.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Layout, Margin, RichText, Sense, Stroke,
    StrokeKind, Ui,
};
use tokio::sync::mpsc;

use rdesk_core::capture::{self, Monitor};
use rdesk_core::events::HostStatusUpdate;
use rdesk_core::protocol::{ClientMsg, Mods, MouseButton};
use rdesk_core::relay::RelayDevice;
use rdesk_core::util;

use crate::config::{self, AddressEntry, EguiConfig};
use crate::host::{HostEvent, HostHandle, HostLaunch};
use crate::viewer::{self, ViewerEvent, ViewerHandle, ViewerHello};

const BG: Color32 = Color32::from_rgb(12, 15, 21);
const SIDEBAR: Color32 = Color32::from_rgb(17, 21, 29);
const PANEL: Color32 = Color32::from_rgb(23, 28, 38);
const PANEL_RAISED: Color32 = Color32::from_rgb(30, 36, 48);
const BORDER: Color32 = Color32::from_rgb(43, 51, 66);
const TEXT: Color32 = Color32::from_rgb(239, 243, 250);
const TEXT_SOFT: Color32 = Color32::from_rgb(190, 199, 214);
const MUTED: Color32 = Color32::from_rgb(133, 145, 165);
const ACCENT: Color32 = Color32::from_rgb(28, 132, 255);
const GREEN: Color32 = Color32::from_rgb(73, 214, 163);
const AMBER: Color32 = Color32::from_rgb(240, 166, 58);
const AMBER_TEXT: Color32 = Color32::from_rgb(255, 213, 146);
const AMBER_BG: Color32 = Color32::from_rgb(70, 43, 10);
const RED: Color32 = Color32::from_rgb(240, 105, 115);

pub fn install_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(13, 17, 24);
    visuals.faint_bg_color = Color32::from_rgb(19, 24, 33);
    visuals.code_bg_color = Color32::from_rgb(12, 16, 22);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.menu_corner_radius = CornerRadius::same(9);
    visuals.hyperlink_color = Color32::from_rgb(110, 174, 255);
    visuals.error_fg_color = RED;
    visuals.warn_fg_color = AMBER;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(28, 132, 255, 100);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.weak_text_color = Some(MUTED);

    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_SOFT);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(9);

    visuals.widgets.inactive.bg_fill = PANEL_RAISED;
    visuals.widgets.inactive.weak_bg_fill = PANEL_RAISED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_SOFT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 46, 61);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(38, 46, 61);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(67, 80, 103));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = Color32::from_rgb(26, 78, 148);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(26, 78, 148);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    visuals.widgets.open.bg_fill = PANEL_RAISED;
    visuals.widgets.open.weak_bg_fill = PANEL_RAISED;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.open.corner_radius = CornerRadius::same(8);

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(11.0, 6.0);
    style.spacing.interact_size.y = 28.0;
    ctx.set_style_of(egui::Theme::Dark, style);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Address,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeTab {
    Saved,
    Recent,
    Relay,
}

enum UpdateTaskEvent {
    ApprovalCode {
        id: String,
        code: String,
    },
    Done {
        id: String,
        result: Result<String, String>,
    },
}

struct PendingApproval {
    request_id: String,
    peer: String,
    name: String,
    code: String,
    decision: tokio::sync::oneshot::Sender<bool>,
}

#[derive(Clone)]
struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

#[derive(Default)]
struct ViewerStats {
    fps: f32,
    kbps: f32,
    width: u32,
    height: u32,
}

pub struct RdeskApp {
    config: EguiConfig,
    page: Page,
    home_tab: HomeTab,
    remote_update_enabled: bool,
    relay_devices: Vec<RelayDevice>,
    relay_loading: bool,
    relay_error: Option<String>,
    relay_rx: Option<mpsc::UnboundedReceiver<Result<Vec<RelayDevice>, String>>>,
    relay_last_refresh: Option<Instant>,
    update_tx: mpsc::UnboundedSender<UpdateTaskEvent>,
    update_rx: mpsc::UnboundedReceiver<UpdateTaskEvent>,
    updating_hosts: HashSet<String>,
    update_approval_codes: HashMap<String, String>,
    bulk_update: Option<(usize, usize, usize)>,
    local_ip: String,
    hostname: String,
    monitors: Vec<Monitor>,
    show_password: bool,

    host_tx: mpsc::UnboundedSender<HostEvent>,
    host_rx: mpsc::UnboundedReceiver<HostEvent>,
    host_handle: Option<HostHandle>,
    host_port: Option<u16>,
    host_running: bool,
    host_connected: bool,
    host_peer: Option<String>,
    host_monitor: String,
    host_stats: ViewerStats,
    host_relay: bool,
    approvals: Vec<PendingApproval>,
    logs: Vec<String>,

    target: String,
    password: String,
    viewer_handle: Option<ViewerHandle>,
    viewer_rx: Option<mpsc::UnboundedReceiver<ViewerEvent>>,
    viewer_active: bool,
    viewer_target: String,
    viewer_status: String,
    viewer_error: Option<String>,
    viewer_hello: Option<ViewerHello>,
    viewer_connected: bool,
    viewer_input_enabled: bool,
    viewer_view_only: bool,
    viewer_approval_code: Option<String>,
    viewer_stats: ViewerStats,
    viewer_texture: Option<egui::TextureHandle>,
    viewer_frame_size: Option<(u32, u32)>,
    viewer_pending_frame: Option<Vec<u8>>,
    viewer_displays: Vec<rdesk_core::protocol::DisplayInfo>,
    viewer_selected_display: Option<usize>,
    viewer_pressed_keys: HashMap<String, (String, String, Mods)>,

    addr_label: String,
    addr_target: String,
    addr_notes: String,
    master_dialog_open: bool,
    master_dialog_draft: String,
    master_dialog_confirm: String,
    master_dialog_error: Option<String>,
    toasts: Vec<Toast>,
    last_view_only_title: bool,
}

impl RdeskApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let config = config::load();
        let (host_tx, host_rx) = mpsc::unbounded_channel();
        let (update_tx, update_rx) = mpsc::unbounded_channel();
        let monitors = capture::list_monitors().unwrap_or_default();
        Self {
            config,
            page: Page::Home,
            home_tab: HomeTab::Saved,
            remote_update_enabled: false,
            relay_devices: Vec::new(),
            relay_loading: false,
            relay_error: None,
            relay_rx: None,
            relay_last_refresh: None,
            update_tx,
            update_rx,
            updating_hosts: HashSet::new(),
            update_approval_codes: HashMap::new(),
            bulk_update: None,
            local_ip: util::local_ip(),
            hostname: util::hostname(),
            monitors,
            show_password: false,
            host_tx,
            host_rx,
            host_handle: None,
            host_port: None,
            host_running: false,
            host_connected: false,
            host_peer: None,
            host_monitor: "Display 1".to_string(),
            host_stats: ViewerStats::default(),
            host_relay: false,
            approvals: Vec::new(),
            logs: Vec::new(),
            target: String::new(),
            password: String::new(),
            viewer_handle: None,
            viewer_rx: None,
            viewer_active: false,
            viewer_target: String::new(),
            viewer_status: String::new(),
            viewer_error: None,
            viewer_hello: None,
            viewer_connected: false,
            viewer_input_enabled: true,
            viewer_view_only: false,
            viewer_approval_code: None,
            viewer_stats: ViewerStats::default(),
            viewer_texture: None,
            viewer_frame_size: None,
            viewer_pending_frame: None,
            viewer_displays: Vec::new(),
            viewer_selected_display: None,
            viewer_pressed_keys: HashMap::new(),
            addr_label: String::new(),
            addr_target: String::new(),
            addr_notes: String::new(),
            master_dialog_open: false,
            master_dialog_draft: String::new(),
            master_dialog_confirm: String::new(),
            master_dialog_error: None,
            toasts: Vec::new(),
            last_view_only_title: false,
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            error,
            at: Instant::now(),
        });
        self.toasts.truncate(4);
    }

    fn save_config(&mut self) {
        if let Err(err) = config::save(&self.config) {
            self.toast(err, true);
        }
    }

    fn direct_address(&self) -> String {
        format!(
            "{}:{}",
            self.local_ip,
            self.host_port.unwrap_or(self.config.host_port)
        )
    }

    fn start_host(&mut self) {
        if self.host_handle.is_some() {
            return;
        }
        let monitor = self
            .monitors
            .iter()
            .find(|monitor| monitor.index == self.config.monitor_index)
            .or_else(|| self.monitors.first())
            .cloned();
        let Some(monitor) = monitor else {
            self.toast("No display monitor is available for hosting", true);
            return;
        };
        if !self.config.relay_url.trim().is_empty() && self.config.relay_secret.trim().len() < 16 {
            self.toast("The relay secret must be at least 16 characters", true);
            return;
        }
        let relay = if self.config.relay_url.trim().is_empty() {
            None
        } else {
            match rdesk_core::relay::normalize_base(&self.config.relay_url) {
                Ok(_) => self.config.relay(),
                Err(err) => {
                    self.toast(err, true);
                    return;
                }
            }
        };
        let launch = HostLaunch {
            id: self.config.id.clone(),
            password: self.config.password.clone(),
            master_password: if self.config.master_password.is_empty() {
                None
            } else {
                Some(self.config.master_password.clone())
            },
            hostname: self.hostname.clone(),
            port: self.config.host_port,
            discovery_port: self.config.discovery_port,
            monitor,
            allow_input: true,
            allow_multiple: self.config.allow_multiple_viewers,
            relay,
        };
        match HostHandle::start(launch, self.host_tx.clone()) {
            Ok((handle, port)) => {
                self.host_handle = Some(handle);
                self.host_port = Some(port);
                self.host_running = true;
                self.host_error_clear();
                self.logs.push(format!("Host listening on port {port}"));
            }
            Err(err) => self.toast(err, true),
        }
    }

    fn host_error_clear(&mut self) {
        self.host_connected = false;
        self.host_peer = None;
    }

    fn stop_host(&mut self) {
        if let Some(mut handle) = self.host_handle.take() {
            handle.stop();
        }
        self.host_running = false;
        self.host_connected = false;
        self.host_peer = None;
        self.host_relay = false;
    }

    fn start_viewer(&mut self) {
        let target = self.target.trim().to_string();
        if target.is_empty() {
            self.toast("Enter a device ID or address", true);
            return;
        }
        self.stop_viewer();
        let password = self.password.clone();
        let cfg = self.config.clone();
        let (handle, rx) = viewer::start(target.clone(), password, cfg);
        self.viewer_handle = Some(handle);
        self.viewer_rx = Some(rx);
        self.viewer_active = true;
        self.viewer_target = target;
        self.viewer_status = "Contacting device…".to_string();
        self.viewer_error = None;
        self.viewer_hello = None;
        self.viewer_connected = false;
        self.viewer_input_enabled = true;
        self.viewer_approval_code = None;
        self.viewer_stats = ViewerStats::default();
        self.viewer_texture = None;
        self.viewer_frame_size = None;
        self.viewer_pending_frame = None;
        self.viewer_displays.clear();
        self.viewer_selected_display = None;
        self.viewer_pressed_keys.clear();
    }

    fn stop_viewer(&mut self) {
        if let Some(mut handle) = self.viewer_handle.take() {
            handle.stop();
        }
        self.viewer_rx = None;
        self.viewer_active = false;
        self.viewer_connected = false;
        self.viewer_texture = None;
        self.viewer_frame_size = None;
        self.viewer_pending_frame = None;
        self.viewer_displays.clear();
        self.viewer_selected_display = None;
        self.viewer_pressed_keys.clear();
    }

    fn process_host_events(&mut self) {
        while let Ok(event) = self.host_rx.try_recv() {
            match event {
                HostEvent::Log(line) => {
                    self.logs.push(line);
                    if self.logs.len() > 200 {
                        self.logs.drain(0..self.logs.len() - 200);
                    }
                }
                HostEvent::Error(line) => {
                    self.logs.push(format!("Error: {line}"));
                    self.toast(line, true);
                }
                HostEvent::Relay(online) => self.host_relay = online,
                HostEvent::Status(update) => match update {
                    HostStatusUpdate::Connected {
                        peer,
                        monitor,
                        allow_input: _,
                    } => {
                        self.host_running = true;
                        self.host_connected = true;
                        self.host_peer = Some(peer);
                        self.host_monitor = monitor;
                    }
                    HostStatusUpdate::Stats {
                        fps,
                        kbps,
                        width,
                        height,
                        allow_input: _,
                    } => {
                        self.host_stats = ViewerStats {
                            fps,
                            kbps,
                            width,
                            height,
                        };
                    }
                    HostStatusUpdate::Peer { label } => self.host_peer = Some(label),
                    HostStatusUpdate::Disconnected { allow_input: _ } => {
                        self.host_connected = false;
                        self.host_peer = None;
                        self.host_stats = ViewerStats::default();
                    }
                    HostStatusUpdate::Stopped => {
                        self.host_running = false;
                        self.host_connected = false;
                        self.host_peer = None;
                        self.host_relay = false;
                    }
                },
                HostEvent::Approval {
                    request_id,
                    peer,
                    name,
                    code,
                    decision,
                } => {
                    self.approvals.push(PendingApproval {
                        request_id,
                        peer,
                        name,
                        code,
                        decision,
                    });
                }
                HostEvent::ApprovalClosed(request_id) => {
                    self.approvals
                        .retain(|approval| approval.request_id != request_id);
                }
            }
        }
    }

    fn process_viewer_events(&mut self) {
        let mut events = Vec::new();
        if let Some(rx) = self.viewer_rx.as_mut() {
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            match event {
                ViewerEvent::ApprovalCode(code) => {
                    self.viewer_approval_code = Some(code);
                    self.viewer_status = "Waiting for the target machine to accept…".to_string();
                }
                ViewerEvent::Hello(hello) => {
                    self.viewer_connected = true;
                    self.viewer_status = "Connected — waiting for frames".to_string();
                    self.viewer_error = None;
                    self.viewer_approval_code = None;
                    self.viewer_input_enabled = hello.input_enabled;
                    self.viewer_stats = ViewerStats {
                        fps: 0.0,
                        kbps: 0.0,
                        width: hello.width,
                        height: hello.height,
                    };
                    self.viewer_frame_size = Some((hello.width, hello.height));
                    let target = if self.viewer_target.is_empty() {
                        hello.host_id.clone()
                    } else {
                        self.viewer_target.clone()
                    };
                    config::remember_recent(
                        &mut self.config,
                        &target,
                        &hello.hostname,
                        &hello.host_id,
                    );
                    self.viewer_target = target;
                    self.viewer_hello = Some(hello);
                }
                ViewerEvent::Frame(bytes) => {
                    self.viewer_pending_frame = Some(bytes);
                }
                ViewerEvent::Stats {
                    fps,
                    kbps,
                    width,
                    height,
                    input_enabled,
                } => {
                    self.viewer_stats = ViewerStats {
                        fps,
                        kbps,
                        width,
                        height,
                    };
                    self.viewer_input_enabled = input_enabled;
                }
                ViewerEvent::InputState(enabled) => self.viewer_input_enabled = enabled,
                ViewerEvent::Displays(displays, selected) => {
                    self.viewer_displays = displays;
                    self.viewer_selected_display = Some(selected);
                }
                ViewerEvent::Info(message) => {
                    self.viewer_status = message;
                }
                ViewerEvent::Error(message) => {
                    self.viewer_error = Some(message.clone());
                    self.viewer_status = message.clone();
                    self.toast(message, true);
                }
                ViewerEvent::Closed(reason) => {
                    self.viewer_connected = false;
                    self.viewer_approval_code = None;
                    self.viewer_status = reason.clone();
                    if !self.viewer_target.is_empty() {
                        self.toast(format!("Session ended: {reason}"), false);
                    }
                }
            }
        }
    }

    fn process_background_events(&mut self) {
        if let Some(rx) = self.relay_rx.as_mut() {
            match rx.try_recv() {
                Ok(result) => {
                    self.relay_loading = false;
                    self.relay_rx = None;
                    match result {
                        Ok(devices) => {
                            self.relay_devices = devices;
                            self.relay_error = None;
                        }
                        Err(err) => {
                            self.relay_devices.clear();
                            self.relay_error = Some(err);
                        }
                    }
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    self.relay_loading = false;
                    self.relay_rx = None;
                    self.relay_error = Some("The relay request stopped unexpectedly".to_string());
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
            }
        }

        let mut updates = Vec::new();
        while let Ok(event) = self.update_rx.try_recv() {
            updates.push(event);
        }
        for event in updates {
            match event {
                UpdateTaskEvent::ApprovalCode { id, code } => {
                    self.update_approval_codes.insert(id.clone(), code.clone());
                    let label = self.relay_label(&id);
                    self.toast(
                        format!(
                            "Approval code {} for {} — accept it on the host.",
                            format_code(&code),
                            label
                        ),
                        false,
                    );
                }
                UpdateTaskEvent::Done { id, result } => {
                    self.updating_hosts.remove(&id);
                    self.update_approval_codes.remove(&id);
                    let label = self.relay_label(&id);
                    let succeeded = result.is_ok();
                    if self.bulk_update.is_none() {
                        match result {
                            Ok(message) => self.toast(format!("{label}: {message}"), false),
                            Err(err) => {
                                self.toast(format!("Remote update failed for {label}: {err}"), true)
                            }
                        }
                    } else if let Err(err) = &result {
                        self.toast(format!("Remote update failed for {label}: {err}"), true);
                    }
                    let mut summary = None;
                    if let Some((remaining, _total, successes)) = self.bulk_update.as_mut() {
                        *remaining = remaining.saturating_sub(1);
                        if succeeded {
                            *successes += 1;
                        }
                        if *remaining == 0 {
                            let (_, total, successes) =
                                self.bulk_update.take().expect("bulk state");
                            summary = Some((total, successes));
                        }
                    }
                    if let Some((total, successes)) = summary {
                        let failed = total.saturating_sub(successes);
                        if failed == 0 {
                            self.toast(
                                format!(
                                    "Update started on {successes} machine{}",
                                    if successes == 1 { "" } else { "s" }
                                ),
                                false,
                            );
                        } else {
                            self.toast(
                                format!(
                                    "Update started on {successes} machine{}; {failed} failed",
                                    if successes == 1 { "" } else { "s" }
                                ),
                                true,
                            );
                        }
                    }
                    if succeeded && (self.bulk_update.is_none() || summary.is_some()) {
                        self.refresh_relay_devices();
                    }
                }
            }
        }
    }

    fn relay_label(&self, id: &str) -> String {
        self.relay_devices
            .iter()
            .find(|device| device.id == id)
            .map(|device| {
                if device.name.trim().is_empty() {
                    format_id(&device.id)
                } else {
                    device.name.clone()
                }
            })
            .unwrap_or_else(|| format_id(id))
    }

    fn refresh_relay_devices(&mut self) {
        if self.relay_loading {
            return;
        }
        if self.config.relay().is_none() {
            self.relay_devices.clear();
            self.relay_error =
                Some("No relay server configured. Add one in Settings › Network.".to_string());
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.relay_rx = Some(rx);
        self.relay_loading = true;
        self.relay_error = None;
        self.relay_last_refresh = Some(Instant::now());
        let cfg = self.config.clone();
        std::thread::spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(viewer::list_relay_devices(&cfg)),
                Err(err) => Err(format!("Could not start the relay request: {err}")),
            };
            let _ = tx.send(result);
        });
    }

    fn request_remote_update(&mut self, device: &RelayDevice, bulk: bool) {
        let id = device.id.clone();
        if id.is_empty() || self.updating_hosts.contains(&id) {
            return;
        }
        let label = if device.name.trim().is_empty() {
            format_id(&id)
        } else {
            device.name.clone()
        };
        let target = format!("relay:{id}");
        let password = self.password.trim().to_string();
        let cfg = self.config.clone();
        self.updating_hosts.insert(id.clone());
        self.update_approval_codes.remove(&id);
        if !bulk {
            self.toast(format!("Requesting immediate update for {label}…"), false);
        }
        let tx = self.update_tx.clone();
        let task_id = id.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let result = match runtime {
                Ok(runtime) => {
                    let approval_tx = tx.clone();
                    let approval_id = task_id.clone();
                    runtime.block_on(viewer::remote_update(
                        &target,
                        &password,
                        &cfg,
                        move |code| {
                            let _ = approval_tx.send(UpdateTaskEvent::ApprovalCode {
                                id: approval_id.clone(),
                                code,
                            });
                        },
                    ))
                }
                Err(err) => Err(format!("Could not start the update request: {err}")),
            };
            let _ = tx.send(UpdateTaskEvent::Done {
                id: task_id,
                result,
            });
        });
    }

    fn update_all_relay_hosts(&mut self) {
        let devices: Vec<RelayDevice> = self
            .relay_devices
            .iter()
            .filter(|device| {
                device.id != self.config.id
                    && device_needs_update(device)
                    && !self.updating_hosts.contains(&device.id)
            })
            .cloned()
            .collect();
        if devices.is_empty() {
            return;
        }
        let total = devices.len();
        self.bulk_update = Some((total, total, 0));
        self.toast(
            format!(
                "Requesting immediate updates for {total} online machine{}…",
                if total == 1 { "" } else { "s" }
            ),
            false,
        );
        for device in &devices {
            self.request_remote_update(device, true);
        }
    }

    fn handle_hidden_hotkeys(&mut self, ctx: &egui::Context) {
        let events = ctx.input(|input| input.events.clone());
        let mut keys = Vec::new();
        for event in &events {
            if let egui::Event::Key {
                pressed: true,
                repeat: false,
                ..
            } = event
            {
                if let Some(key) = hidden_hotkey_key(event) {
                    keys.push(key);
                }
            }
        }
        if keys.is_empty() {
            return;
        }
        ctx.input_mut(|input| {
            input
                .events
                .retain(|event| hidden_hotkey_key(event).is_none());
        });
        for key in keys {
            match key {
                egui::Key::V => {
                    self.viewer_view_only = !self.viewer_view_only;
                    let next = self.viewer_view_only;
                    self.toast(
                        if next {
                            "View-only mode enabled for all sessions"
                        } else {
                            "Full control enabled for all sessions"
                        },
                        false,
                    );
                }
                egui::Key::R => {
                    self.remote_update_enabled = !self.remote_update_enabled;
                    if self.remote_update_enabled {
                        self.page = Page::Home;
                        self.home_tab = HomeTab::Relay;
                        self.refresh_relay_devices();
                        self.toast(
                            "Remote update mode enabled — Relay tab visible with Update buttons for older hosts",
                            false,
                        );
                    } else {
                        if self.home_tab == HomeTab::Relay {
                            self.home_tab = HomeTab::Saved;
                        }
                        self.toast("Remote update mode disabled", false);
                    }
                }
                egui::Key::M => self.open_master_dialog(),
                _ => {}
            }
        }
    }

    fn open_master_dialog(&mut self) {
        self.master_dialog_draft.clear();
        self.master_dialog_confirm.clear();
        self.master_dialog_error = None;
        self.master_dialog_open = true;
    }

    fn close_master_dialog(&mut self) {
        self.master_dialog_open = false;
        self.master_dialog_draft.clear();
        self.master_dialog_confirm.clear();
        self.master_dialog_error = None;
    }

    fn master_password_modal(&mut self, ctx: &egui::Context) {
        if !self.master_dialog_open {
            return;
        }
        let draft = &mut self.master_dialog_draft;
        let confirm = &mut self.master_dialog_confirm;
        let error = &mut self.master_dialog_error;
        let mut cancel = false;
        let mut submit = false;
        egui::Window::new("Change master password")
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.label(
                    RichText::new(
                        "Enter a new hidden system master password for this computer. It is kept separate from the host password shown on Home and works as an alternate password for connections. Anyone who knows it can connect without an approval prompt. Active viewers stay connected.",
                    )
                    .size(11.5)
                    .color(TEXT_SOFT),
                );
                ui.add_space(8.0);
                ui.label(RichText::new("Master password").size(10.5).color(MUTED));
                ui.add(
                    egui::TextEdit::singleline(&mut *draft)
                        .password(true)
                        .hint_text("At least 12 characters")
                        .desired_width(f32::INFINITY),
                );
                ui.label(
                    RichText::new("Confirm master password")
                        .size(10.5)
                        .color(MUTED),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut *confirm)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                if !draft.is_empty() && draft.len() < 12 {
                    ui.label(
                        RichText::new("Use at least 12 characters.")
                            .size(10.5)
                            .color(RED),
                    );
                }
                if !confirm.is_empty() && *draft != *confirm {
                    ui.label(
                        RichText::new("Passwords do not match.")
                            .size(10.5)
                            .color(RED),
                    );
                }
                if let Some(message) = error.as_ref() {
                    ui.label(RichText::new(message).size(10.5).color(RED));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let can_submit = draft.len() >= 12 && *draft == *confirm;
                    if ui
                        .add_enabled(
                            can_submit,
                            egui::Button::new(RichText::new("Change password").strong())
                                .fill(ACCENT),
                        )
                        .clicked()
                    {
                        submit = true;
                    }
                });
            });
        if cancel {
            self.close_master_dialog();
            return;
        }
        if !submit {
            return;
        }
        let draft = self.master_dialog_draft.clone();
        let confirm = self.master_dialog_confirm.clone();
        if draft.len() < 12 || draft.len() > 64 {
            self.master_dialog_error = Some("Use 12 to 64 characters.".to_string());
            return;
        }
        if draft != confirm {
            self.master_dialog_error = Some("Passwords do not match.".to_string());
            return;
        }
        self.config.master_password = draft.clone();
        self.save_config();
        if let Some(handle) = self.host_handle.as_ref() {
            handle.set_master_password(if draft.is_empty() { None } else { Some(draft) });
        }
        self.close_master_dialog();
        self.toast(
            "Master password changed. The host password on Home was not changed.",
            false,
        );
    }

    fn decode_pending_frame(&mut self, ctx: &egui::Context) {
        let Some(bytes) = self.viewer_pending_frame.take() else {
            return;
        };
        let Ok(image) = image::load_from_memory(&bytes) else {
            return;
        };
        let rgba = image.to_rgba8();
        let (width, height) = rgba.dimensions();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            rgba.as_raw(),
        );
        if let Some(texture) = self.viewer_texture.as_mut() {
            texture.set(color, egui::TextureOptions::LINEAR);
        } else {
            self.viewer_texture =
                Some(ctx.load_texture("rdesk-remote-frame", color, egui::TextureOptions::LINEAR));
        }
        self.viewer_frame_size = Some((width, height));
    }

    fn update_viewer_title(&mut self, ctx: &egui::Context) {
        let wanted = self.viewer_view_only;
        if wanted != self.last_view_only_title {
            self.last_view_only_title = wanted;
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(if wanted {
                "rDesk — View Only".to_string()
            } else {
                "rDesk".to_string()
            }));
        }
    }

    fn send_input(&self, message: ClientMsg) {
        if !self.viewer_active || self.viewer_view_only || !self.viewer_input_enabled {
            return;
        }
        if let Some(handle) = self.viewer_handle.as_ref() {
            handle.send(message);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            logo(ui, 34.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("rDesk").size(18.0).strong().color(TEXT));
                ui.label(
                    RichText::new("REMOTE DESKTOP")
                        .size(9.0)
                        .color(MUTED)
                        .strong(),
                );
            });
        });
        ui.add_space(22.0);
        ui.label(RichText::new("WORKSPACE").size(9.5).color(MUTED).strong());
        ui.add_space(4.0);
        if nav_button(ui, "Remote Control", self.page == Page::Home) {
            self.page = Page::Home;
        }
        if nav_button(ui, "Address Book", self.page == Page::Address) {
            self.page = Page::Address;
        }
        if nav_button(ui, "Settings", self.page == Page::Settings) {
            self.page = Page::Settings;
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("rDesk v{}", rdesk_core::APP_VERSION))
                    .size(10.0)
                    .color(MUTED),
            );
            ui.label(
                RichText::new(if self.config.relay_url.is_empty() {
                    "LAN only"
                } else if self.host_relay {
                    "LAN + relay"
                } else {
                    "LAN · relay offline"
                })
                .size(10.0)
                .color(MUTED),
            );
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(CornerRadius::same(11))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        status_dot(
                            ui,
                            if self.host_connected {
                                AMBER
                            } else if self.host_running {
                                GREEN
                            } else {
                                MUTED
                            },
                        );
                        ui.label(
                            RichText::new(if self.host_connected {
                                "Session active"
                            } else if self.host_running {
                                "Host online"
                            } else {
                                "Host offline"
                            })
                            .size(12.5)
                            .strong()
                            .color(TEXT),
                        );
                    });
                    ui.label(
                        RichText::new(if self.host_connected {
                            format!(
                                "{} is connected to this device.",
                                self.host_peer.as_deref().unwrap_or("A viewer")
                            )
                        } else if self.host_running {
                            "Listening for encrypted sessions.".to_string()
                        } else {
                            "Start remote control to accept connections.".to_string()
                        })
                        .size(10.5)
                        .color(MUTED),
                    );
                });
        });
    }

    fn page_header(&self, ui: &mut Ui, kicker: &str, title: &str, subtitle: &str) {
        ui.label(
            RichText::new(kicker.to_uppercase())
                .size(10.5)
                .color(ACCENT)
                .strong(),
        );
        ui.label(RichText::new(title).size(27.0).strong().color(TEXT));
        ui.label(RichText::new(subtitle).size(12.5).color(MUTED));
        ui.add_space(14.0);
    }

    fn home_page(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.page_header(
                    ui,
                    "Remote control",
                    "Your desktop, within reach.",
                    "Securely view and control another machine on your LAN or self-hosted relay.",
                );
                ui.columns(2, |columns| {
                    self.device_card(&mut columns[0]);
                    self.connect_card(&mut columns[1]);
                });
                ui.add_space(14.0);
                egui::CollapsingHeader::new(
                    RichText::new(format!("Host log ({})", self.logs.len()))
                        .size(12.5)
                        .color(TEXT_SOFT),
                )
                .default_open(false)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(180.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if self.logs.is_empty() {
                                ui.label(RichText::new("No events yet.").size(11.0).color(MUTED));
                            }
                            for line in &self.logs {
                                ui.label(
                                    RichText::new(line).size(10.5).monospace().color(TEXT_SOFT),
                                );
                            }
                        });
                });
            });
    }

    fn device_card(&mut self, ui: &mut Ui) {
        card(ui, "THIS DEVICE", |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if self.host_connected {
                        "In session"
                    } else if self.host_running {
                        "Online"
                    } else {
                        "Offline"
                    })
                    .size(10.5)
                    .color(if self.host_running { GREEN } else { MUTED })
                    .strong(),
                );
            });
            ui.label(RichText::new("Your ID").size(11.0).color(MUTED));
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format_id(&self.config.id))
                        .size(27.0)
                        .monospace()
                        .color(Color32::from_rgb(57, 181, 240))
                        .strong(),
                );
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(format_id(&self.config.id));
                    self.toast("ID copied", false);
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Direct address").size(10.5).color(MUTED));
                ui.label(
                    RichText::new(self.direct_address())
                        .size(10.5)
                        .monospace()
                        .color(TEXT_SOFT),
                );
                if ui.small_button("Copy address").clicked() {
                    ui.ctx().copy_text(self.direct_address());
                    self.toast("Address copied", false);
                }
            });
            let relay_label = if self.config.relay_url.trim().is_empty() {
                "not configured".to_string()
            } else if self.host_running {
                if self.host_relay {
                    "connected".to_string()
                } else {
                    "offline".to_string()
                }
            } else {
                self.config.relay_url.clone()
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Relay").size(10.5).color(MUTED));
                ui.label(
                    RichText::new(relay_label)
                        .size(10.5)
                        .monospace()
                        .color(if self.host_relay { GREEN } else { MUTED }),
                );
            });
            ui.separator();
            ui.label(RichText::new("Password").size(11.0).color(MUTED));
            ui.horizontal(|ui| {
                let display = if self.show_password {
                    self.config.password.clone()
                } else {
                    "••••••••••".to_string()
                };
                ui.label(
                    RichText::new(display)
                        .size(15.0)
                        .monospace()
                        .color(TEXT_SOFT),
                );
                if ui
                    .small_button(if self.show_password { "Hide" } else { "Show" })
                    .clicked()
                {
                    self.show_password = !self.show_password;
                }
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(self.config.password.clone());
                    self.toast("Password copied", false);
                }
                if ui.small_button("New").clicked() {
                    self.config.password = util::generate_password();
                    self.save_config();
                    self.toast("A new host password was generated", false);
                }
            });
            ui.label(
                RichText::new("Optional fallback. The normal flow is an on-device approval.")
                    .size(10.0)
                    .color(MUTED),
            );
            ui.separator();
            ui.horizontal(|ui| {
                status_dot(ui, if self.host_running { GREEN } else { MUTED });
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(if self.host_running {
                            "Ready for connections"
                        } else {
                            "Remote control is off"
                        })
                        .size(12.5)
                        .strong()
                        .color(TEXT),
                    );
                    ui.label(
                        RichText::new(if self.host_running {
                            format!("Listening on {}", self.direct_address())
                        } else {
                            "Start hosting to accept encrypted sessions.".to_string()
                        })
                        .size(10.0)
                        .color(MUTED),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if self.host_running { "Stop" } else { "Start" };
                    let button = egui::Button::new(RichText::new(label).strong()).fill(
                        if self.host_running {
                            PANEL_RAISED
                        } else {
                            ACCENT
                        },
                    );
                    if ui.add(button).clicked() {
                        if self.host_running {
                            self.stop_host();
                        } else {
                            self.start_host();
                        }
                    }
                });
            });
            ui.separator();
            egui::Frame::new()
                .fill(Color32::from_rgb(17, 22, 30))
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.label(RichText::new("Default display").size(10.5).color(MUTED));
                    let current = self
                        .monitors
                        .iter()
                        .find(|monitor| monitor.index == self.config.monitor_index)
                        .or_else(|| self.monitors.first());
                    let current_text = current
                        .map(monitor_label)
                        .unwrap_or_else(|| "Primary display".to_string());
                    egui::ComboBox::from_id_salt("home-monitor")
                        .selected_text(current_text)
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            if self.monitors.is_empty() {
                                ui.selectable_value(
                                    &mut self.config.monitor_index,
                                    0,
                                    "Primary display",
                                );
                            }
                            for monitor in &self.monitors {
                                ui.selectable_value(
                                    &mut self.config.monitor_index,
                                    monitor.index,
                                    monitor_label(monitor),
                                );
                            }
                        });
                    ui.add_space(4.0);
                    ui.checkbox(
                        &mut self.config.allow_multiple_viewers,
                        RichText::new("Allow multiple viewers (extra viewers join view-only)")
                            .size(11.0)
                            .color(TEXT_SOFT),
                    );
                });
            ui.add_space(6.0);
            ui.label(
                RichText::new("Keys never leave this device in plaintext.")
                    .size(9.5)
                    .color(MUTED),
            );
        });
    }

    fn connect_card(&mut self, ui: &mut Ui) {
        card(ui, "NEW SESSION", |ui| {
            ui.label(
                RichText::new("Connect to a remote device")
                    .size(22.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new("Enter a 9-digit rDesk ID or a direct IP:port address.")
                    .size(11.5)
                    .color(MUTED),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("Remote ID or address")
                    .size(10.5)
                    .color(MUTED),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.target)
                    .hint_text("123 456 789  or  192.168.1.20:47100")
                    .desired_width(f32::INFINITY),
            );
            ui.label(
                RichText::new("Host password (optional)")
                    .size(10.5)
                    .color(MUTED),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.password)
                    .password(true)
                    .hint_text("Leave blank to request approval")
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(
                        "Leave password blank and accept on the host to connect by approval.",
                    )
                    .size(10.0)
                    .color(MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new(RichText::new("Connect →").strong()).fill(ACCENT))
                        .clicked()
                    {
                        self.start_viewer();
                    }
                });
            });
            ui.separator();
            let mut selected_tab = self.home_tab;
            ui.horizontal(|ui| {
                if tab_button(ui, "Saved", selected_tab == HomeTab::Saved) {
                    selected_tab = HomeTab::Saved;
                }
                if tab_button(ui, "Recent", selected_tab == HomeTab::Recent) {
                    selected_tab = HomeTab::Recent;
                }
                if self.remote_update_enabled
                    && tab_button(ui, "Relay", selected_tab == HomeTab::Relay)
                {
                    selected_tab = HomeTab::Relay;
                }
            });
            if selected_tab != self.home_tab {
                self.home_tab = selected_tab;
                if self.home_tab == HomeTab::Relay {
                    self.refresh_relay_devices();
                }
            }
            ui.add_space(4.0);
            match self.home_tab {
                HomeTab::Saved => self.saved_hosts_list(ui),
                HomeTab::Recent => self.recent_hosts_list(ui),
                HomeTab::Relay => self.relay_hosts_list(ui),
            }
        });
    }

    fn saved_hosts_list(&mut self, ui: &mut Ui) {
        if self.config.address_book.is_empty() {
            ui.label(
                RichText::new(
                    "No saved hosts yet. Add one in Address Book, or save a recent connection.",
                )
                .size(10.5)
                .color(MUTED),
            );
            return;
        }
        let entries = self.config.address_book.clone();
        for entry in entries {
            egui::Frame::new()
                .fill(PANEL_RAISED)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&entry.label).size(12.0).strong().color(TEXT));
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}",
                                    format_id(&entry.host_id),
                                    entry.target
                                ))
                                .size(10.0)
                                .color(MUTED),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Connect").clicked() {
                                self.target = entry.target.clone();
                                self.start_viewer();
                            }
                        });
                    });
                });
        }
    }

    fn recent_hosts_list(&mut self, ui: &mut Ui) {
        if self.config.recent.is_empty() {
            ui.label(
                RichText::new("No recent hosts yet. Devices you connect to appear here.")
                    .size(10.5)
                    .color(MUTED),
            );
            return;
        }
        let recent = self.config.recent.clone();
        for entry in recent.into_iter().take(10) {
            ui.horizontal(|ui| {
                let label = if entry.label.is_empty() {
                    entry.target.clone()
                } else {
                    entry.label.clone()
                };
                ui.vertical(|ui| {
                    ui.label(RichText::new(label).size(11.5).color(TEXT_SOFT));
                    ui.label(RichText::new(&entry.target).size(10.0).color(MUTED));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Connect").clicked() {
                        self.target = entry.target.clone();
                        self.start_viewer();
                    }
                });
            });
        }
    }

    fn relay_hosts_list(&mut self, ui: &mut Ui) {
        let devices: Vec<RelayDevice> = self
            .relay_devices
            .iter()
            .filter(|device| device.id != self.config.id)
            .cloned()
            .collect();
        let updateable = devices
            .iter()
            .filter(|device| device_needs_update(device))
            .count();
        let mut refresh = false;
        let mut update_all = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Relay hosts ({} online)", devices.len()))
                    .size(11.5)
                    .color(TEXT_SOFT)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.relay_loading,
                        egui::Button::new(
                            RichText::new(if self.relay_loading {
                                "Refreshing…"
                            } else {
                                "Refresh"
                            })
                            .size(11.0),
                        ),
                    )
                    .clicked()
                {
                    refresh = true;
                }
                let label = if self.bulk_update.is_some() {
                    "Updating all…".to_string()
                } else if updateable > 0 {
                    format!("Update all ({updateable})")
                } else {
                    "Update all".to_string()
                };
                if ui
                    .add_enabled(
                        updateable > 0 && self.bulk_update.is_none(),
                        egui::Button::new(RichText::new(label).size(11.0)),
                    )
                    .clicked()
                {
                    update_all = true;
                }
            });
        });
        if refresh {
            self.refresh_relay_devices();
        }
        if update_all {
            self.update_all_relay_hosts();
        }
        ui.add_space(4.0);
        if devices.is_empty() {
            if let Some(err) = self.relay_error.clone() {
                ui.label(RichText::new("Relay list unavailable").strong().color(TEXT));
                ui.label(RichText::new(err).size(10.5).color(RED));
            } else {
                let title = if self.relay_loading {
                    "Checking the relay…"
                } else {
                    "No other devices online"
                };
                let detail = if self.config.relay().is_some() {
                    "Start remote control on another device that uses this relay."
                } else {
                    "No relay server configured. Add one in Settings › Network."
                };
                ui.label(RichText::new(title).strong().color(TEXT));
                ui.label(RichText::new(detail).size(10.5).color(MUTED));
            }
            return;
        }
        for device in devices {
            let id = device.id.clone();
            let name = if device.name.trim().is_empty() {
                "Unnamed device".to_string()
            } else {
                device.name.clone()
            };
            let needs_update = device_needs_update(&device);
            let updating = self.updating_hosts.contains(&id);
            let approval_code = self.update_approval_codes.get(&id).cloned();
            let mut connect = false;
            let mut update = false;
            egui::Frame::new()
                .fill(PANEL_RAISED)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&name).size(12.0).strong().color(TEXT));
                            let version = if device.version.trim().is_empty() {
                                String::new()
                            } else {
                                format!(" · v{}", device.version.trim_start_matches('v'))
                            };
                            let mut detail = format!("{} · via relay{version}", format_id(&id));
                            if device.busy {
                                detail.push_str(" · In session");
                            }
                            ui.label(RichText::new(detail).size(10.0).color(MUTED));
                            if let Some(code) = &approval_code {
                                ui.label(
                                    RichText::new(format!(
                                        "Approval code {} — accept it on the host",
                                        format_code(code)
                                    ))
                                    .size(10.0)
                                    .color(AMBER_TEXT),
                                );
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !device.busy,
                                    egui::Button::new(RichText::new("Use").size(11.0)),
                                )
                                .clicked()
                            {
                                connect = true;
                            }
                            if needs_update || updating {
                                let label = if updating { "Updating…" } else { "Update" };
                                if ui
                                    .add_enabled(
                                        !updating,
                                        egui::Button::new(RichText::new(label).size(11.0)),
                                    )
                                    .clicked()
                                {
                                    update = true;
                                }
                            }
                        });
                    });
                });
            if update {
                self.request_remote_update(&device, false);
            }
            if connect {
                self.target = id;
                self.start_viewer();
            }
        }
        if let Some(err) = self.relay_error.clone() {
            ui.label(
                RichText::new(format!("Relay list unavailable: {err}"))
                    .size(10.0)
                    .color(RED),
            );
        }
    }

    fn address_page(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.page_header(
                    ui,
                    "Contacts",
                    "Address Book",
                    "Devices you can reach by 9-digit ID, LAN address, or your relay.",
                );
                card(ui, "ADD DEVICE", |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Name").size(10.5).color(MUTED));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.addr_label)
                                    .hint_text("Office PC")
                                    .desired_width(180.0),
                            );
                        });
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("Device ID or address")
                                    .size(10.5)
                                    .color(MUTED),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.addr_target)
                                    .hint_text("123 456 789 or 192.168.1.20:47100")
                                    .desired_width(230.0),
                            );
                        });
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Notes").size(10.5).color(MUTED));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.addr_notes)
                                    .hint_text("Optional")
                                    .desired_width(180.0),
                            );
                        });
                        if ui.button("Add").clicked() {
                            let label = self.addr_label.trim().to_string();
                            let target = self.addr_target.trim().to_string();
                            if target.is_empty() {
                                self.toast("Enter a device ID or address", true);
                            } else {
                                let host_id = util::normalize_id(&target).unwrap_or_default();
                                let entry = AddressEntry::new(
                                    if label.is_empty() {
                                        target.clone()
                                    } else {
                                        label
                                    },
                                    target,
                                    host_id,
                                    self.addr_notes.trim().to_string(),
                                );
                                self.config.address_book.push(entry);
                                self.addr_label.clear();
                                self.addr_target.clear();
                                self.addr_notes.clear();
                                self.save_config();
                                self.toast("Address book updated", false);
                            }
                        }
                    });
                });
                ui.add_space(12.0);
                if self.config.address_book.is_empty() {
                    ui.label(
                        RichText::new("No saved devices yet.")
                            .size(12.0)
                            .color(MUTED),
                    );
                    return;
                }
                let entries = self.config.address_book.clone();
                for entry in entries {
                    egui::Frame::new()
                        .fill(PANEL)
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(&entry.label).size(13.0).strong().color(TEXT),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {}",
                                            format_id(&entry.host_id),
                                            entry.target
                                        ))
                                        .size(10.5)
                                        .monospace()
                                        .color(MUTED),
                                    );
                                    if !entry.notes.is_empty() {
                                        ui.label(
                                            RichText::new(&entry.notes).size(10.5).color(MUTED),
                                        );
                                    }
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.button("Delete").clicked() {
                                        self.config.address_book.retain(|item| item.id != entry.id);
                                        self.save_config();
                                        self.toast("Removed from the address book", false);
                                    }
                                    if ui.add(egui::Button::new("Connect").fill(ACCENT)).clicked() {
                                        self.target = entry.target.clone();
                                        self.start_viewer();
                                    }
                                });
                            });
                        });
                    ui.add_space(6.0);
                }
            });
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.page_header(
                    ui,
                    "Preferences",
                    "Settings",
                    "Manage this device's identity, network listener, and streaming defaults.",
                );
                card(ui, "IDENTITY & SECURITY", |ui| {
                    ui.label(RichText::new("Device ID").size(11.0).color(MUTED));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format_id(&self.config.id))
                                .size(17.0)
                                .monospace()
                                .color(Color32::from_rgb(57, 181, 240)),
                        );
                        if ui.small_button("Generate new ID").clicked() && !self.host_running {
                            self.config.id = util::generate_id();
                            self.save_config();
                            self.toast("Device ID generated", false);
                        }
                    });
                    ui.label(RichText::new("Host password").size(11.0).color(MUTED));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.config.password)
                                .password(true)
                                .desired_width(260.0),
                        );
                        if ui.small_button("Generate").clicked() {
                            self.config.password = util::generate_password();
                            self.save_config();
                            self.toast("A new host password was generated", false);
                        }
                    });
                    ui.checkbox(
                        &mut self.config.allow_multiple_viewers,
                        "Allow up to four viewers (extra viewers join view-only)",
                    );
                });
                ui.add_space(10.0);
                card(ui, "NETWORK", |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Host port").size(11.0).color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut self.config.host_port).range(1024..=65535),
                        );
                        ui.label(RichText::new("Discovery port").size(11.0).color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut self.config.discovery_port)
                                .range(1024..=65535),
                        );
                    });
                    ui.label(RichText::new("Relay URL").size(11.0).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.config.relay_url)
                            .hint_text("wss://relay.example.com")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(RichText::new("Relay secret").size(11.0).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.config.relay_secret)
                            .password(true)
                            .hint_text("Shared RELAY_SECRET (at least 16 characters)")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Local address: {}:{} · Host name: {}",
                            self.local_ip, self.config.host_port, self.hostname
                        ))
                        .size(10.5)
                        .monospace()
                        .color(MUTED),
                    );
                });
                ui.add_space(10.0);
                card(ui, "DISPLAY & STREAMING", |ui| {
                    ui.label(RichText::new("Default display").size(11.0).color(MUTED));
                    let current = self
                        .monitors
                        .iter()
                        .find(|monitor| monitor.index == self.config.monitor_index)
                        .or_else(|| self.monitors.first());
                    let current_text = current
                        .map(monitor_label)
                        .unwrap_or_else(|| "Primary display".to_string());
                    egui::ComboBox::from_id_salt("settings-monitor")
                        .selected_text(current_text)
                        .width(300.0)
                        .show_ui(ui, |ui| {
                            if self.monitors.is_empty() {
                                ui.selectable_value(
                                    &mut self.config.monitor_index,
                                    0,
                                    "Primary display",
                                );
                            }
                            for monitor in &self.monitors {
                                ui.selectable_value(
                                    &mut self.config.monitor_index,
                                    monitor.index,
                                    monitor_label(monitor),
                                );
                            }
                        });
                    ui.label(
                        RichText::new("Viewer quality preset")
                            .size(11.0)
                            .color(MUTED),
                    );
                    egui::ComboBox::from_id_salt("settings-quality")
                        .selected_text(self.config.viewer_preset.clone())
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for value in ["speed", "balanced", "quality"] {
                                ui.selectable_value(
                                    &mut self.config.viewer_preset,
                                    value.to_string(),
                                    value,
                                );
                            }
                        });
                });
                ui.add_space(10.0);
                if ui
                    .add(egui::Button::new(RichText::new("Save settings").strong()).fill(ACCENT))
                    .clicked()
                {
                    self.config = self.config.clone().validate();
                    if let Some(handle) = self.host_handle.as_ref() {
                        handle.set_password(self.config.password.clone());
                        handle.set_master_password(if self.config.master_password.is_empty() {
                            None
                        } else {
                            Some(self.config.master_password.clone())
                        });
                    }
                    self.save_config();
                    self.toast("Settings saved", false);
                }
            });
    }

    fn draw_viewer(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        egui::Panel::top("viewer-toolbar")
            .frame(
                egui::Frame::new()
                    .fill(if self.viewer_view_only {
                        AMBER_BG
                    } else {
                        SIDEBAR
                    })
                    .inner_margin(Margin::symmetric(14, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("← Disconnect").clicked() {
                        self.stop_viewer();
                        return;
                    }
                    if let Some(hello) = &self.viewer_hello {
                        ui.label(
                            RichText::new(format!(
                                "{} · {}",
                                hello.hostname,
                                format_id(&hello.host_id)
                            ))
                            .strong()
                            .color(if self.viewer_view_only {
                                AMBER_TEXT
                            } else {
                                TEXT
                            }),
                        );
                    } else {
                        ui.label(RichText::new(&self.viewer_target).strong().color(TEXT));
                    }
                    if self.viewer_connected {
                        let stats = if self.viewer_stats.width > 0 && self.viewer_stats.height > 0 {
                            format!(
                                "{}×{} · {} fps · {} Mbps",
                                self.viewer_stats.width,
                                self.viewer_stats.height,
                                self.viewer_stats.fps.round(),
                                self.viewer_stats.kbps / 1000.0
                            )
                        } else {
                            format!(
                                "{} fps · {} Mbps",
                                self.viewer_stats.fps.round(),
                                self.viewer_stats.kbps / 1000.0
                            )
                        };
                        ui.label(
                            RichText::new(stats)
                                .size(10.5)
                                .color(if self.viewer_view_only {
                                    AMBER_TEXT
                                } else {
                                    MUTED
                                }),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let view_only_color = if self.viewer_view_only {
                            AMBER_TEXT
                        } else {
                            TEXT
                        };
                        ui.checkbox(
                            &mut self.viewer_view_only,
                            RichText::new("View only").strong().color(view_only_color),
                        );
                        if self.viewer_displays.len() > 1 {
                            let selected = self.viewer_selected_display.unwrap_or(0);
                            let text = self
                                .viewer_displays
                                .iter()
                                .find(|display| display.index == selected)
                                .map(display_label)
                                .unwrap_or_else(|| "Display".to_string());
                            egui::ComboBox::from_id_salt("viewer-display")
                                .selected_text(text)
                                .width(190.0)
                                .show_ui(ui, |ui| {
                                    let mut chosen = selected;
                                    for display in &self.viewer_displays {
                                        ui.selectable_value(
                                            &mut chosen,
                                            display.index,
                                            display_label(display),
                                        );
                                    }
                                    if chosen != selected {
                                        self.viewer_selected_display = Some(chosen);
                                        if !self.viewer_view_only {
                                            self.send_input(ClientMsg::SelectDisplay {
                                                index: chosen,
                                            });
                                        }
                                    }
                                });
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(if self.viewer_view_only {
                        Color32::from_rgb(28, 19, 5)
                    } else {
                        Color32::from_rgb(8, 10, 14)
                    })
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                if response.clicked() || response.drag_started() {
                    response.request_focus();
                }
                let focused = response.has_focus();
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, Color32::from_rgb(8, 10, 14));

                let remote_dims = self
                    .viewer_frame_size
                    .or_else(|| self.viewer_hello.as_ref().map(|hello| (hello.width, hello.height)))
                    .unwrap_or((16, 9));
                let fit_rect = fit_rect(rect, remote_dims.0 as f32, remote_dims.1 as f32);

                if let Some(texture) = &self.viewer_texture {
                    painter.image(
                        texture.id(),
                        fit_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    let message = if let Some(error) = &self.viewer_error {
                        error.clone()
                    } else if let Some(code) = &self.viewer_approval_code {
                        format!(
                            "Waiting for approval on the target machine\nCompare code {} with the target\n{}\n{}",
                            format_code(code),
                            self.viewer_status,
                            "Leave the password blank and click Accept on the host."
                        )
                    } else {
                        self.viewer_status.clone()
                    };
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        message,
                        egui::FontId::proportional(14.0),
                        if self.viewer_error.is_some() { RED } else { TEXT_SOFT },
                    );
                }

                if self.viewer_view_only {
                    painter.rect_stroke(
                        rect,
                        CornerRadius::ZERO,
                        Stroke::new(3.0, AMBER),
                        StrokeKind::Inside,
                    );
                    let banner = egui::Rect::from_min_max(
                        egui::pos2(rect.left() + 12.0, rect.top() + 10.0),
                        egui::pos2(rect.right() - 12.0, rect.top() + 58.0),
                    );
                    painter.rect_filled(banner, CornerRadius::same(11), AMBER_BG);
                    painter.rect_stroke(
                        banner,
                        CornerRadius::same(11),
                        Stroke::new(2.0, AMBER),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        banner.center(),
                        Align2::CENTER_CENTER,
                        "VIEW ONLY MODE — Input is not being sent to the remote host",
                        egui::FontId::proportional(14.0),
                        AMBER_TEXT,
                    );
                } else if self.viewer_connected {
                    painter.text(
                        egui::pos2(rect.right() - 14.0, rect.bottom() - 14.0),
                        Align2::RIGHT_BOTTOM,
                        "Full control",
                        egui::FontId::proportional(11.0),
                        GREEN,
                    );
                }

                if !self.viewer_connected {
                    let button_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.center().x, rect.center().y + 54.0),
                        egui::vec2(130.0, 30.0),
                    );
                    let button = ui.interact(
                        button_rect,
                        ui.make_persistent_id("viewer-back"),
                        Sense::click(),
                    );
                    if button.clicked() {
                        self.stop_viewer();
                        return;
                    }
                    painter.rect_filled(button_rect, CornerRadius::same(8), PANEL_RAISED);
                    painter.rect_stroke(
                        button_rect,
                        CornerRadius::same(8),
                        Stroke::new(1.0, BORDER),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        button_rect.center(),
                        Align2::CENTER_CENTER,
                        "Back to Home",
                        egui::FontId::proportional(12.0),
                        TEXT,
                    );
                } else if !self.viewer_view_only && self.viewer_input_enabled && !focused {
                    painter.text(
                        egui::pos2(rect.center().x, rect.top() + 22.0),
                        Align2::CENTER_CENTER,
                        "Click the remote screen to send keyboard and mouse input",
                        egui::FontId::proportional(12.0),
                        TEXT_SOFT,
                    );
                }

                if self.viewer_connected {
                    self.handle_viewer_input(ctx, fit_rect, focused);
                }
            });
    }

    fn handle_viewer_input(&mut self, ctx: &egui::Context, fit_rect: egui::Rect, focused: bool) {
        if self.viewer_view_only || !self.viewer_input_enabled {
            return;
        }
        let events = ctx.input(|input| input.events.clone());
        let pointer_pos = ctx.input(|input| input.pointer.hover_pos());
        let mut messages = Vec::new();
        for event in events {
            match event {
                egui::Event::PointerMoved(pos) => {
                    if fit_rect.contains(pos) {
                        let (x, y) = normalize_pointer(pos, fit_rect);
                        messages.push(ClientMsg::Pointer { x, y });
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    if fit_rect.contains(pos) {
                        let (x, y) = normalize_pointer(pos, fit_rect);
                        let button = match button {
                            egui::PointerButton::Primary => MouseButton::Left,
                            egui::PointerButton::Secondary => MouseButton::Right,
                            egui::PointerButton::Middle => MouseButton::Middle,
                            egui::PointerButton::Extra1 => MouseButton::Back,
                            egui::PointerButton::Extra2 => MouseButton::Forward,
                        };
                        messages.push(ClientMsg::Button {
                            button,
                            down: pressed,
                            x,
                            y,
                        });
                    }
                }
                egui::Event::MouseWheel { delta, .. } => {
                    if pointer_pos.is_some_and(|pos| fit_rect.contains(pos)) {
                        messages.push(ClientMsg::Wheel {
                            dx: delta.x,
                            dy: delta.y,
                        });
                    }
                }
                egui::Event::Text(text) if focused => {
                    if !text.is_empty() {
                        messages.push(ClientMsg::TypeText { text });
                    }
                }
                egui::Event::Paste(text) if focused => {
                    if !text.is_empty() {
                        messages.push(ClientMsg::TypeText { text });
                    }
                }
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } if focused => {
                    let chosen = physical_key.unwrap_or(key);
                    let mapping = viewer::key_mapping(chosen);
                    if let Some((code, key_name)) = mapping {
                        let printable =
                            code.starts_with("Key") || code.starts_with("Digit") || code == "Space";
                        let shortcut = modifiers.ctrl || modifiers.alt || modifiers.mac_cmd;
                        if !printable || shortcut || !pressed {
                            if printable && !shortcut && pressed {
                                continue;
                            }
                            if printable && !shortcut && !repeat {
                                continue;
                            }
                            let mods = viewer::modifiers(modifiers);
                            if pressed {
                                self.viewer_pressed_keys
                                    .insert(code.clone(), (code.clone(), key_name.clone(), mods));
                            } else {
                                self.viewer_pressed_keys.remove(&code);
                            }
                            let repeated = repeat && (printable || code.starts_with("F"));
                            messages.push(ClientMsg::Key {
                                code,
                                key: key_name,
                                down: pressed,
                                mods,
                                repeat: repeated,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(handle) = self.viewer_handle.as_ref() {
            for message in messages {
                handle.send(message);
            }
        }
    }

    fn approval_modal(&mut self, ctx: &egui::Context) {
        let Some(index) = self.approvals.len().checked_sub(1) else {
            return;
        };
        let mut decision = None;
        let approval = &self.approvals[index];
        egui::Window::new("Connection request")
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(
                    RichText::new(format!("Accept connection from {}?", approval.name))
                        .size(16.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "A viewer at {} wants to control this device.",
                        approval.peer
                    ))
                    .color(MUTED),
                );
                ui.label(
                    RichText::new(format!(
                        "Compare the verification code {} with the code shown on the viewer.",
                        format_code(&approval.code)
                    ))
                    .color(TEXT_SOFT),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Deny").clicked() {
                        decision = Some(false);
                    }
                    if ui
                        .add(egui::Button::new(RichText::new("Accept").strong()).fill(ACCENT))
                        .clicked()
                    {
                        decision = Some(true);
                    }
                });
            });
        if let Some(accept) = decision {
            let approval = self.approvals.remove(index);
            let _ = approval.decision.send(accept);
        }
    }

    fn toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts
            .retain(|toast| now.duration_since(toast.at) < Duration::from_secs(5));
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("rdesk-toasts"))
            .anchor(Align2::RIGHT_BOTTOM, [-14.0, -14.0])
            .show(ctx, |ui| {
                for toast in &self.toasts {
                    egui::Frame::new()
                        .fill(if toast.error {
                            Color32::from_rgb(64, 24, 30)
                        } else {
                            PANEL_RAISED
                        })
                        .stroke(Stroke::new(1.0, if toast.error { RED } else { BORDER }))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&toast.text).size(11.5).color(if toast.error {
                                RED
                            } else {
                                TEXT
                            }));
                        });
                }
            });
    }
}

impl eframe::App for RdeskApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.process_host_events();
        self.process_viewer_events();
        self.process_background_events();
        self.handle_hidden_hotkeys(&ctx);
        if self.remote_update_enabled
            && self.page == Page::Home
            && self.home_tab == HomeTab::Relay
            && self.config.relay().is_some()
            && !self.relay_loading
            && self
                .relay_last_refresh
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            self.refresh_relay_devices();
        }
        self.decode_pending_frame(&ctx);
        self.update_viewer_title(&ctx);
        if self.viewer_active {
            self.draw_viewer(ui, &ctx);
        } else {
            egui::Panel::left("rdesk-sidebar")
                .exact_size(224.0)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(SIDEBAR)
                        .inner_margin(Margin::symmetric(14, 16)),
                )
                .show(ui, |ui| self.sidebar(ui));
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(Margin::symmetric(24, 20)),
                )
                .show(ui, |ui| match self.page {
                    Page::Home => self.home_page(ui),
                    Page::Address => self.address_page(ui),
                    Page::Settings => self.settings_page(ui),
                });
        }
        self.approval_modal(&ctx);
        self.master_password_modal(&ctx);
        self.toasts(&ctx);
        if self.host_handle.is_some() || self.viewer_active {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.remote_update_enabled
            || self.relay_loading
            || !self.updating_hosts.is_empty()
            || self.bulk_update.is_some()
            || !self.toasts.is_empty()
        {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

fn card(ui: &mut Ui, kicker: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(13))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.label(RichText::new(kicker).size(9.5).strong().color(MUTED));
            ui.add_space(2.0);
            add(ui);
        });
}

fn tab_button(ui: &mut Ui, label: &str, active: bool) -> bool {
    let button = egui::Button::new(RichText::new(label).size(11.5).strong().color(if active {
        TEXT
    } else {
        TEXT_SOFT
    }))
    .fill(if active {
        Color32::from_rgb(26, 65, 116)
    } else {
        PANEL_RAISED
    })
    .stroke(if active {
        Stroke::new(1.0, ACCENT)
    } else {
        Stroke::new(1.0, BORDER)
    });
    ui.add(button).clicked()
}

fn nav_button(ui: &mut Ui, label: &str, active: bool) -> bool {
    let button = egui::Button::new(RichText::new(label).size(13.0).strong().color(if active {
        TEXT
    } else {
        TEXT_SOFT
    }))
    .fill(if active {
        Color32::from_rgb(26, 65, 116)
    } else {
        Color32::TRANSPARENT
    })
    .stroke(if active {
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(60, 145, 255, 110))
    } else {
        Stroke::NONE
    })
    .min_size(egui::vec2(ui.available_width(), 34.0));
    ui.add(button).clicked()
}

fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn logo(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(9), ACCENT);
    painter.rect_stroke(
        egui::Rect::from_min_size(
            egui::pos2(rect.left() + size * 0.22, rect.top() + size * 0.26),
            egui::vec2(size * 0.56, size * 0.4),
        ),
        CornerRadius::same(3),
        Stroke::new(2.0, Color32::WHITE),
        StrokeKind::Inside,
    );
    painter.circle_filled(
        egui::pos2(rect.center().x, rect.top() + size * 0.46),
        size * 0.08,
        Color32::WHITE,
    );
}

fn format_id(id: &str) -> String {
    let compact: String = id.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if compact.len() == 9 {
        format!("{} {} {}", &compact[0..3], &compact[3..6], &compact[6..9])
    } else if compact.is_empty() {
        id.to_string()
    } else {
        compact
    }
}

fn format_code(code: &str) -> String {
    if code.len() == 6 {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_string()
    }
}

fn hidden_hotkey_key(event: &egui::Event) -> Option<egui::Key> {
    let egui::Event::Key {
        key,
        physical_key,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    if !modifiers.ctrl || !modifiers.shift || !modifiers.alt || modifiers.mac_cmd {
        return None;
    }
    let chosen = physical_key.unwrap_or(*key);
    matches!(chosen, egui::Key::M | egui::Key::R | egui::Key::V).then_some(chosen)
}

fn parse_version(value: &str) -> Vec<u64> {
    value
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .take(3)
        .filter_map(|part| part.parse().ok())
        .collect()
}

fn is_older_version(version: &str, current: &str) -> bool {
    let left = parse_version(version);
    let right = parse_version(current);
    if left.is_empty() || right.is_empty() {
        return false;
    }
    for index in 0..3 {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        if a != b {
            return a < b;
        }
    }
    false
}

fn device_needs_update(device: &RelayDevice) -> bool {
    !device.version.trim().is_empty() && is_older_version(&device.version, rdesk_core::APP_VERSION)
}

fn monitor_label(monitor: &Monitor) -> String {
    format!(
        "Display {}{} ({}×{})",
        monitor.index + 1,
        if monitor.primary { " · Primary" } else { "" },
        monitor.width,
        monitor.height
    )
}

fn display_label(display: &rdesk_core::protocol::DisplayInfo) -> String {
    if display.index == capture::ALL_MONITORS_INDEX {
        format!("All displays ({}×{})", display.width, display.height)
    } else {
        format!(
            "Display {}{} ({}×{})",
            display.index + 1,
            if display.primary { " · Primary" } else { "" },
            display.width,
            display.height
        )
    }
}

fn fit_rect(area: egui::Rect, remote_width: f32, remote_height: f32) -> egui::Rect {
    let rw = remote_width.max(1.0);
    let rh = remote_height.max(1.0);
    let scale = (area.width() / rw).min(area.height() / rh);
    let size = egui::vec2(rw * scale, rh * scale);
    egui::Rect::from_center_size(area.center(), size)
}

fn normalize_pointer(pos: egui::Pos2, rect: egui::Rect) -> (f32, f32) {
    let x = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let y = ((pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn hidden_shortcuts_require_ctrl_shift_and_alt() {
        let all = egui::Modifiers {
            alt: true,
            ctrl: true,
            shift: true,
            mac_cmd: false,
            command: true,
        };
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::R, all)),
            Some(egui::Key::R)
        );
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::M, all)),
            Some(egui::Key::M)
        );
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::V, all)),
            Some(egui::Key::V)
        );
        let missing_shift = egui::Modifiers {
            shift: false,
            ..all
        };
        assert_eq!(
            hidden_hotkey_key(&key_event(egui::Key::R, missing_shift)),
            None
        );
        assert_eq!(hidden_hotkey_key(&key_event(egui::Key::A, all)), None);
    }

    #[test]
    fn relay_update_compares_versions_numerically() {
        assert!(is_older_version("0.4.9", "0.4.10"));
        assert!(is_older_version("v0.4.43", "0.4.44"));
        assert!(!is_older_version("0.4.44", "0.4.44"));
        assert!(!is_older_version("0.5.0", "0.4.99"));
        assert!(!is_older_version("", "0.4.44"));
        assert!(parse_version("v1.2.3-beta").starts_with(&[1, 2, 3]));
    }
}
