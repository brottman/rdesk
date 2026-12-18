use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::WriteHalf;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::config::{self, Config};
use crate::engine::crypto::{ChannelCrypto, Intro};
use crate::engine::BoxedIo;
use rdesk_core::events::{ApprovalRequest, HostEvents, HostStatusUpdate};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    pub running: bool,
    pub port: u16,
    pub connected: bool,
    pub peer: Option<String>,
    pub fps: f32,
    pub kbps: f32,
    pub width: u32,
    pub height: u32,
    pub monitor: String,
    pub allow_input: bool,
    pub relay: bool,
}

impl HostStatus {
    fn initial(config: &Config) -> Self {
        Self {
            running: false,
            port: config.host_port,
            connected: false,
            peer: None,
            fps: 0.0,
            kbps: 0.0,
            width: 0,
            height: 0,
            monitor: "Display 1".to_string(),
            allow_input: config.allow_input,
            relay: false,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerClosed {
    pub viewer_id: u64,
    pub reason: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRequestEvent {
    pub request_id: String,
    pub peer: String,
    pub name: String,
    pub code: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalWaiting {
    pub code: String,
    pub peer: String,
    pub address: String,
}

pub struct PendingRequest {
    pub id: String,
    pub sender: oneshot::Sender<bool>,
}

pub struct HostRuntime {
    pub id: u64,
    pub cancel: CancellationToken,
    pub input_enabled: Arc<AtomicBool>,
    pub allow_multiple: Arc<AtomicBool>,
    pub password: Arc<Mutex<String>>,
    pub master_password: Arc<Mutex<Option<String>>>,
}

pub struct ViewerRuntime {
    pub cancel: CancellationToken,
}

/// The viewer's approval stream while the host prompt is open. A password typed
/// in that window is written over this same authenticated connection.
pub struct PendingPassword {
    pub write: WriteHalf<BoxedIo>,
    pub channel: ChannelCrypto,
    pub intro: Intro,
}

pub struct AppState {
    pub config: Mutex<Config>,
    pub host: Mutex<Option<HostRuntime>>,
    /// One entry per open viewer tab, keyed by the viewer id returned to the UI.
    pub viewers: Mutex<HashMap<u64, ViewerRuntime>>,
    /// Only one approval handshake can be in flight at a time because the
    /// password channel is shared.
    pub viewer_connecting: AtomicBool,
    pub pending_request: Mutex<Option<PendingRequest>>,
    pub pending_password: tokio::sync::Mutex<Option<PendingPassword>>,
    pub host_status: Mutex<HostStatus>,
    runtime_seq: AtomicU64,
    /// Desktop tray lifecycle: active once the tray icon exists, quitting
    /// once Quit was chosen from it (so window-close may really close), and
    /// hinted once the "running in the tray" notice has been shown.
    pub tray_active: AtomicBool,
    pub tray_quitting: AtomicBool,
    pub tray_hint_shown: AtomicBool,
}

impl AppState {
    pub fn new(app: &AppHandle) -> Result<Self, String> {
        let config = config::load(app)?;
        let status = HostStatus::initial(&config);
        Ok(Self {
            config: Mutex::new(config),
            host: Mutex::new(None),
            viewers: Mutex::new(HashMap::new()),
            viewer_connecting: AtomicBool::new(false),
            pending_request: Mutex::new(None),
            pending_password: tokio::sync::Mutex::new(None),
            host_status: Mutex::new(status),
            runtime_seq: AtomicU64::new(1),
            tray_active: AtomicBool::new(false),
            tray_quitting: AtomicBool::new(false),
            tray_hint_shown: AtomicBool::new(false),
        })
    }

    pub fn config(&self) -> Config {
        self.config.lock().expect("config lock poisoned").clone()
    }

    pub fn save_config(&self, app: &AppHandle, config: &Config) -> Result<(), String> {
        config::save(app, config)?;
        *self.config.lock().expect("config lock poisoned") = config.clone();
        Ok(())
    }

    pub fn next_runtime_id(&self) -> u64 {
        self.runtime_seq.fetch_add(1, Ordering::Relaxed)
    }

}

pub fn update_host_status(app: &AppHandle, update: impl FnOnce(&mut HostStatus)) {
    let state = app.state::<AppState>();
    let status = {
        let mut guard = state.host_status.lock().expect("host status lock poisoned");
        update(&mut guard);
        guard.clone()
    };
    let _ = app.emit("host-status", status);
}

/// Append a timestamped diagnostic line to `session.log` in the app config
/// directory. Session errors otherwise only appear in a transient toast.
pub fn log_event(app: &AppHandle, message: impl AsRef<str>) {
    use std::io::Write;

    let Ok(dir) = app.path().app_config_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("session.log");
    if std::fs::metadata(&path)
        .map(|meta| meta.len() > 512 * 1024)
        .unwrap_or(false)
    {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{} {}", crate::util::now_ms(), message.as_ref());
    }
}

pub fn emit_host_error(app: &AppHandle, message: impl Into<String>) {
    let message = message.into();
    log_event(app, format!("host error: {message}"));
    let _ = app.emit("host-error", message);
}

pub fn emit_viewer_closed(app: &AppHandle, viewer_id: u64, reason: impl Into<String>) {
    let reason = reason.into();
    log_event(app, format!("viewer {viewer_id} closed: {reason}"));
    let _ = app.emit(
        "viewer-closed",
        ViewerClosed {
            viewer_id,
            reason,
        },
    );
}

/// Tauri-backed host events for the portable, in-process host. The service and
/// agent provide the same trait over their IPC pipe.
pub struct TauriHostEvents {
    app: AppHandle,
}

impl TauriHostEvents {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl HostEvents for TauriHostEvents {
    fn log(&self, message: String) {
        log_event(&self.app, message);
    }

    fn error(&self, message: String) {
        emit_host_error(&self.app, message);
    }

    fn status(&self, update: HostStatusUpdate) {
        update_host_status(&self.app, |status| apply_host_status(status, update));
    }

    fn open_approval(&self, request: ApprovalRequest) -> Result<oneshot::Receiver<bool>, String> {
        let (sender, receiver) = oneshot::channel();
        {
            let state = self.app.state::<AppState>();
            let mut slot = state
                .pending_request
                .lock()
                .expect("pending request lock poisoned");
            if slot.is_some() {
                return Err("Another access request is already pending".to_string());
            }
            *slot = Some(PendingRequest {
                id: request.request_id.clone(),
                sender,
            });
        }
        let _ = self.app.emit(
            "connection-request",
            ConnectionRequestEvent {
                request_id: request.request_id,
                peer: request.peer,
                name: request.name,
                code: request.code,
            },
        );
        Ok(receiver)
    }

    fn close_approval(&self, request_id: &str) {
        {
            let state = self.app.state::<AppState>();
            let mut slot = state
                .pending_request
                .lock()
                .expect("pending request lock poisoned");
            if slot.as_ref().is_some_and(|request| request.id == request_id) {
                slot.take();
            }
        }
        let _ = self
            .app
            .emit("connection-request-closed", request_id.to_string());
    }

    fn request_update(&self) -> Result<(), String> {
        #[cfg(windows)]
        {
            let app = self.app.clone();
            tauri::async_runtime::spawn(async move {
                match crate::updates::install_remote_update(app.clone()).await {
                    Ok(message) => log_event(&app, format!("remote update: {message}")),
                    Err(err) => {
                        log_event(&app, format!("remote update failed: {err}"));
                        let _ = app.emit("host-error", format!("Remote update failed: {err}"));
                    }
                }
            });
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err(
                "This host cannot self-update on this platform; update rDesk with its package manager"
                    .to_string(),
            )
        }
    }

    fn request_restart(&self) -> Result<(), String> {
        log_event(&self.app, "viewer requested a machine restart");
        match rdesk_core::power::request_restart() {
            Ok(()) => {
                log_event(&self.app, "machine restart scheduled");
                Ok(())
            }
            Err(err) => {
                log_event(&self.app, format!("machine restart failed: {err}"));
                Err(err)
            }
        }
    }

    fn request_windows_update(&self) -> Result<String, String> {
        let message =
            "Windows Update requires the installed rDesk Windows service on this host"
                .to_string();
        log_event(&self.app, format!("Windows Update rejected: {message}"));
        Err(message)
    }
}

fn apply_host_status(status: &mut HostStatus, update: HostStatusUpdate) {
    match update {
        HostStatusUpdate::Connected {
            peer,
            monitor,
            allow_input,
        } => {
            status.running = true;
            status.connected = true;
            status.peer = Some(peer);
            status.monitor = monitor;
            status.width = 0;
            status.height = 0;
            status.fps = 0.0;
            status.kbps = 0.0;
            status.allow_input = allow_input;
        }
        HostStatusUpdate::Stats {
            fps,
            kbps,
            width,
            height,
            allow_input,
        } => {
            status.fps = fps;
            status.kbps = kbps;
            status.width = width;
            status.height = height;
            status.allow_input = allow_input;
        }
        HostStatusUpdate::Peer { label } => {
            status.peer = Some(label);
        }
        HostStatusUpdate::Disconnected { allow_input } => {
            status.connected = false;
            status.peer = None;
            status.fps = 0.0;
            status.kbps = 0.0;
            status.allow_input = allow_input;
        }
        HostStatusUpdate::Stopped => {
            status.running = false;
            status.connected = false;
            status.peer = None;
            status.fps = 0.0;
            status.kbps = 0.0;
            status.relay = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_closed_event_carries_the_viewer_id() {
        let event = ViewerClosed {
            viewer_id: 42,
            reason: "ended".to_string(),
        };
        let value = serde_json::to_value(event).unwrap();
        assert_eq!(value["viewerId"], 42);
        assert_eq!(value["reason"], "ended");
    }

    fn status() -> HostStatus {
        HostStatus {
            running: false,
            port: 47100,
            connected: false,
            peer: None,
            fps: 0.0,
            kbps: 0.0,
            width: 0,
            height: 0,
            monitor: "Display 1".to_string(),
            allow_input: true,
            relay: true,
        }
    }

    #[test]
    fn host_status_updates_follow_the_session_lifecycle() {
        let mut value = status();
        apply_host_status(
            &mut value,
            HostStatusUpdate::Connected {
                peer: "viewer · 192.168.1.2".to_string(),
                monitor: "Display 1 — 1920×1080".to_string(),
                allow_input: false,
            },
        );
        assert!(value.running && value.connected);
        assert_eq!(value.peer.as_deref(), Some("viewer · 192.168.1.2"));
        assert!(!value.allow_input);

        apply_host_status(
            &mut value,
            HostStatusUpdate::Stats {
                fps: 20.0,
                kbps: 500.0,
                width: 1600,
                height: 900,
                allow_input: true,
            },
        );
        assert_eq!(value.width, 1600);
        assert_eq!(value.fps, 20.0);
        assert!(value.allow_input);

        apply_host_status(
            &mut value,
            HostStatusUpdate::Peer {
                label: "renamed".to_string(),
            },
        );
        assert_eq!(value.peer.as_deref(), Some("renamed"));

        apply_host_status(
            &mut value,
            HostStatusUpdate::Disconnected { allow_input: true },
        );
        assert!(!value.connected);
        assert_eq!(value.peer, None);
        assert_eq!(value.fps, 0.0);

        apply_host_status(&mut value, HostStatusUpdate::Stopped);
        assert!(!value.running);
        assert!(!value.relay);
    }
}
