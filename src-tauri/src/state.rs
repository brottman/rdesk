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
    pub password: Arc<Mutex<String>>,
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
}
