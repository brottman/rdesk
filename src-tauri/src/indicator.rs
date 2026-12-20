//! Floating host-side notification shown while a remote viewer is connected.
//!
//! The window is created by the interactive UI process, stays above other
//! windows, skips the taskbar, and ignores cursor events so it never interferes
//! with either local work or injected remote input.

use std::sync::Mutex;

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::commands::ConnectionIndicatorState;

const LABEL: &str = "connection-indicator";
const WIDTH: f64 = 360.0;
const HEIGHT: f64 = 78.0;
const MARGIN: f64 = 18.0;

static STATE: Mutex<ConnectionIndicatorState> = Mutex::new(ConnectionIndicatorState {
    visible: false,
    peer: None,
    allow_input: true,
});

pub fn state() -> ConnectionIndicatorState {
    STATE
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

pub fn set(
    app: &AppHandle,
    visible: bool,
    peer: Option<String>,
    allow_input: bool,
) -> Result<(), String> {
    let state = {
        let mut guard = STATE
            .lock()
            .map_err(|_| "connection indicator lock poisoned".to_string())?;
        guard.visible = visible;
        guard.peer = peer;
        guard.allow_input = allow_input;
        guard.clone()
    };

    if !visible {
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.hide();
        }
        return Ok(());
    }

    let window = match app.get_webview_window(LABEL) {
        Some(window) => window,
        None => create(app)?,
    };
    let _ = window.emit("connection-indicator", &state);
    window
        .show()
        .map_err(|err| format!("could not show the connection indicator: {err}"))?;
    let _ = window.set_always_on_top(true);
    let _ = window.set_ignore_cursor_events(true);
    Ok(())
}

fn create(app: &AppHandle) -> Result<WebviewWindow, String> {
    let window = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App("index.html".into()),
    )
    .title("rDesk connection")
    .inner_size(WIDTH, HEIGHT)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .closable(false)
    .decorations(false)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .skip_taskbar(true)
    .focused(false)
    .focusable(false)
    .transparent(true)
    .shadow(false)
    .visible(false)
    .initialization_script("window.__RDESK_CONNECTION_INDICATOR__ = true;")
    .build()
    .map_err(|err| format!("could not create the connection indicator: {err}"))?;
    let _ = window.set_ignore_cursor_events(true);
    position(&window);
    Ok(window)
}

fn position(window: &WebviewWindow) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let width = (WIDTH * scale).round() as i32;
    let height = (HEIGHT * scale).round() as i32;
    let margin = (MARGIN * scale).round() as i32;
    let x = area.position.x + area.size.width as i32 - width - margin;
    let y = area.position.y + area.size.height as i32 - height - margin;
    let _ = window.set_position(PhysicalPosition::new(x, y));
}
