//! Desktop tray icon.
//!
//! The tray belongs to the UI process, not the Windows service: the service
//! keeps hosting headless whether or not a tray exists. The icon is the
//! user's ambient view of that hosting — status at a glance, reopen the
//! window, copy the device ID, restart the service, check for updates, or
//! quit the UI. Closing the main window hides to the tray (see `lib.rs`)
//! instead of quitting, so the icon is also how the UI is brought back.

use std::sync::{Arc, Mutex};

use tauri::{
    menu::{Menu, MenuItem, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager,
};

use crate::commands::TrayStatusUpdate;
use crate::service_client::ServiceClient;
use crate::state::AppState;

struct TrayState {
    icon: Mutex<Option<TrayIcon>>,
    status_item: Mutex<Option<MenuItem<tauri::Wry>>>,
    hosting_item: Mutex<Option<MenuItem<tauri::Wry>>>,
    restart_item: Mutex<Option<MenuItem<tauri::Wry>>>,
}

pub fn install(app: &AppHandle) -> Result<(), String> {
    let open = MenuItemBuilder::with_id("open", "Open rDesk")
        .build(app)
        .map_err(|e| e.to_string())?;
    let copy_id = MenuItemBuilder::with_id("copy-id", "Copy device ID")
        .build(app)
        .map_err(|e| e.to_string())?;
    let status = MenuItemBuilder::with_id("status", "rDesk")
        .enabled(false)
        .build(app)
        .map_err(|e| e.to_string())?;
    let hosting = MenuItemBuilder::with_id("toggle-hosting", "Start hosting")
        .build(app)
        .map_err(|e| e.to_string())?;
    let restart = MenuItemBuilder::with_id("restart-service", "Restart Windows service")
        .build(app)
        .map_err(|e| e.to_string())?;
    let settings = MenuItemBuilder::with_id("settings", "Settings…")
        .build(app)
        .map_err(|e| e.to_string())?;
    let updates = MenuItemBuilder::with_id("check-updates", "Check for updates…")
        .build(app)
        .map_err(|e| e.to_string())?;
    let quit = MenuItemBuilder::with_id("quit", "Quit rDesk")
        .build(app)
        .map_err(|e| e.to_string())?;
    let sep1 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    let sep2 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;

    let menu = Menu::with_items(
        app,
        &[
            &open, &copy_id, &status, &sep1, &hosting, &restart, &settings, &updates, &sep2,
            &quit,
        ],
    )
    .map_err(|e| e.to_string())?;

    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| "no default window icon".to_string())?;

    app.manage(TrayState {
        icon: Mutex::new(None),
        status_item: Mutex::new(Some(status)),
        hosting_item: Mutex::new(Some(hosting)),
        restart_item: Mutex::new(Some(restart)),
    });

    let tray = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .tooltip("rDesk")
        .icon(icon)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            let activate = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick { .. }
            );
            if activate {
                show_window(tray.app_handle());
            }
        })
        .build(app)
        .map_err(|e| e.to_string())?;

    if let Some(state) = app.try_state::<TrayState>() {
        *state.icon.lock().expect("tray icon lock poisoned") = Some(tray);
    }
    if let Some(state) = app.try_state::<AppState>() {
        state
            .tray_active
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    Ok(())
}

/// Refresh the menu status line, hosting toggle, and tooltip from the same
/// status/config the UI renders. Called by the `set_tray_status` command
/// whenever that state changes.
pub fn update(app: &AppHandle, update: &TrayStatusUpdate) {
    let Some(state) = app.try_state::<TrayState>() else {
        return;
    };
    let text = status_text(update);
    let status_item = state.status_item.lock().expect("tray item lock poisoned");
    if let Some(item) = status_item.as_ref() {
        let _ = item.set_text(&text);
    }
    drop(status_item);
    let hosting_item = state.hosting_item.lock().expect("tray item lock poisoned");
    if let Some(item) = hosting_item.as_ref() {
        if update.service_mode {
            let _ = item.set_text("Hosting (Windows service)");
            let _ = item.set_enabled(false);
        } else {
            let _ = item.set_text(if update.running {
                "Stop hosting"
            } else {
                "Start hosting"
            });
            let _ = item.set_enabled(true);
        }
    }
    drop(hosting_item);
    let restart_item = state.restart_item.lock().expect("tray item lock poisoned");
    if let Some(item) = restart_item.as_ref() {
        let _ = item.set_enabled(update.service_mode);
    }
    drop(restart_item);
    let icon = state.icon.lock().expect("tray icon lock poisoned");
    if let Some(icon) = icon.as_ref() {
        let _ = icon.set_tooltip(Some(format!("rDesk — {text}")));
    }
}

fn status_text(update: &TrayStatusUpdate) -> String {
    if let Some(peer) = &update.peer {
        if update.connected {
            return format!("Session with {peer}");
        }
    }
    if !update.running && !update.service_mode {
        return "Hosting stopped".to_string();
    }
    if !update.relay_configured {
        "Hosting · LAN only".to_string()
    } else if update.relay {
        "Hosting · Relay connected".to_string()
    } else {
        "Hosting · Relay offline".to_string()
    }
}

pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn request_quit(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state
            .tray_quitting
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // Exits the UI process only. A running Windows service keeps hosting;
    // the tray menu is also the way back if the user quits by mistake.
    app.exit(0);
}

fn handle_menu(app: &AppHandle, id: &str) {
    match id {
        "open" => show_window(app),
        "copy-id" => copy_device_id(app),
        "toggle-hosting" => toggle_hosting(app),
        "restart-service" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(service) = app.try_state::<Arc<ServiceClient>>() {
                    let _ = service.restart().await;
                }
            });
        }
        "settings" => {
            show_window(app);
            let _ = app.emit("tray-open-settings", ());
        }
        "check-updates" => {
            show_window(app);
            let _ = app.emit("tray-check-updates", ());
        }
        "quit" => request_quit(app),
        _ => {}
    }
}

fn copy_device_id(app: &AppHandle) {
    let id = app
        .try_state::<Arc<ServiceClient>>()
        .and_then(|service| service.status())
        .map(|status| status.id)
        .filter(|id| !id.is_empty())
        .or_else(|| {
            app.try_state::<AppState>()
                .map(|state| state.config().id)
        });
    if let Some(id) = id {
        if let Ok(mut clipboard) = arboard::Clipboard::new() {
            let _ = clipboard.set_text(id);
        }
    }
}

fn toggle_hosting(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(service) = app.try_state::<Arc<ServiceClient>>() {
            if service.connected() {
                return;
            }
        }
        // Copy what is needed out of the borrowed state first; the command
        // calls below take their own state handles.
        let Some((running, monitor_index, allow_input)) = app
            .try_state::<AppState>()
            .map(|state| {
                let config = state.config();
                (
                    state
                        .host_status
                        .lock()
                        .expect("host status lock poisoned")
                        .running,
                    config.monitor_index,
                    config.allow_input,
                )
            })
        else {
            return;
        };
        if running {
            let _ =
                crate::commands::stop_host(app.clone(), app.state(), app.state()).await;
        } else {
            let _ = crate::commands::start_host(
                app.clone(),
                app.state(),
                app.state(),
                monitor_index,
                allow_input,
            )
            .await;
        }
    });
}
