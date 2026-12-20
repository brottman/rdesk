//! Desktop tray icon for the egui app.
//!
//! Uses `tray-icon` with the StatusNotifierItem (ksni) backend on Linux, which
//! runs on its own D-Bus thread and needs no GTK event loop, and the native
//! Win32 / AppKit backends on Windows and macOS. Tray actions are forwarded to
//! the egui event loop over a channel; the callbacks request a repaint so the
//! app reacts even while its window is hidden in the tray.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    CopyId,
    ToggleHosting,
    RestartService,
    Settings,
    CheckUpdates,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayStatus {
    pub running: bool,
    pub connected: bool,
    pub relay: bool,
    pub relay_configured: bool,
    pub service_mode: bool,
}

pub struct TrayHandle {
    icon: TrayIcon,
    status_item: MenuItem,
    hosting_item: MenuItem,
    restart_item: MenuItem,
    rx: Receiver<TrayAction>,
    last_status: Option<TrayStatus>,
    last_peer: Option<String>,
}

impl TrayHandle {
    pub fn install(ctx: &egui::Context) -> Result<Self, String> {
        let open = MenuItem::with_id("open", "Open rDesk", true, None);
        let copy_id = MenuItem::with_id("copy-id", "Copy device ID", true, None);
        let status_item = MenuItem::with_id("status", "rDesk", false, None);
        let hosting_item = MenuItem::with_id("toggle-hosting", "Start hosting", true, None);
        let restart_item =
            MenuItem::with_id("restart-service", "Restart Windows service", true, None);
        let settings = MenuItem::with_id("settings", "Settings…", true, None);
        let updates = MenuItem::with_id("check-updates", "Check for updates…", true, None);
        let quit = MenuItem::with_id("quit", "Quit rDesk", true, None);
        let sep1 = PredefinedMenuItem::separator();
        let sep2 = PredefinedMenuItem::separator();
        let menu = Menu::new();
        menu.append_items(&[
            &open,
            &copy_id,
            &status_item,
            &sep1,
            &hosting_item,
            &restart_item,
            &settings,
            &updates,
            &sep2,
            &quit,
        ])
        .map_err(|err| format!("could not build tray menu: {err}"))?;

        let (tx, rx) = mpsc::channel();
        let menu_tx = tx.clone();
        let menu_ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let action = match event.id().as_ref() {
                "open" => TrayAction::Open,
                "copy-id" => TrayAction::CopyId,
                "toggle-hosting" => TrayAction::ToggleHosting,
                "restart-service" => TrayAction::RestartService,
                "settings" => TrayAction::Settings,
                "check-updates" => TrayAction::CheckUpdates,
                "quit" => TrayAction::Quit,
                _ => return,
            };
            let _ = menu_tx.send(action);
            menu_ctx.request_repaint();
        }));
        let tray_tx = tx;
        let tray_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let activate = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick { .. }
            );
            if activate {
                let _ = tray_tx.send(TrayAction::Open);
                tray_ctx.request_repaint();
            }
        }));

        let mut builder = TrayIconBuilder::new()
            .with_id("main")
            .with_menu(Box::new(menu))
            .with_tooltip("rDesk")
            .with_menu_on_left_click(false);
        if let Some(icon) = load_icon() {
            builder = builder.with_icon(icon);
        }
        let icon = builder
            .build()
            .map_err(|err| format!("could not create tray icon: {err}"))?;

        Ok(Self {
            icon,
            status_item,
            hosting_item,
            restart_item,
            rx,
            last_status: None,
            last_peer: None,
        })
    }

    pub fn poll(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(action) = self.rx.try_recv() {
            actions.push(action);
        }
        actions
    }

    pub fn update(&mut self, status: TrayStatus, peer: Option<&str>) {
        if self.last_status == Some(status) && self.last_peer.as_deref() == peer {
            return;
        }
        self.last_status = Some(status);
        self.last_peer = peer.map(str::to_string);
        let text = status_text(&status, peer);
        self.status_item.set_text(&text);
        if status.service_mode {
            self.hosting_item.set_text("Hosting (Windows service)");
            self.hosting_item.set_enabled(false);
        } else {
            self.hosting_item.set_text(if status.running {
                "Stop hosting"
            } else {
                "Start hosting"
            });
            self.hosting_item.set_enabled(true);
        }
        self.restart_item.set_enabled(status.service_mode);
        let _ = self.icon.set_tooltip(Some(format!("rDesk — {text}")));
    }
}

fn status_text(status: &TrayStatus, peer: Option<&str>) -> String {
    if status.connected {
        if let Some(peer) = peer.filter(|value| !value.trim().is_empty()) {
            return format!("Session with {peer}");
        }
    }
    if !status.running && !status.service_mode {
        return "Hosting stopped".to_string();
    }
    if !status.relay_configured {
        "Hosting · LAN only".to_string()
    } else if status.relay {
        "Hosting · Relay connected".to_string()
    } else {
        "Hosting · Relay offline".to_string()
    }
}

fn load_icon() -> Option<tray_icon::Icon> {
    let bytes: &[u8] = include_bytes!("../../../icons/64x64.png");
    let image = image::load_from_memory(bytes).ok()?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    tray_icon::Icon::from_rgba(rgba.into_raw(), width, height).ok()
}
