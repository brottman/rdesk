//! Non-Windows stand-in for the rDesk host service client.
//!
//! The service is a Windows service that exposes a named-pipe UI protocol. On
//! Linux and macOS there is no service, so the app always uses the in-process
//! host and this client reports "not connected".

use std::sync::Arc;
use std::time::Duration;

use tauri::AppHandle;

use rdesk_core::ipc::{ServiceStatus, UiConfig};

use crate::state::HostStatus;

pub struct ServiceClient;

impl ServiceClient {
    pub fn start(_app: AppHandle) -> Arc<Self> {
        Arc::new(Self)
    }

    pub fn connected(&self) -> bool {
        false
    }

    pub fn status(&self) -> Option<ServiceStatus> {
        None
    }

    pub fn config(&self) -> Option<UiConfig> {
        None
    }

    pub async fn wait_ready(&self, _timeout: Duration) {}

    pub fn respond_approval(&self, _request_id: &str, _accepted: bool) {}

    pub async fn set_password(&self, _password: String) -> Result<UiConfig, String> {
        Err("The rDesk host service is only available on Windows.".to_string())
    }

    pub async fn set_master_password(&self, _password: String) -> Result<UiConfig, String> {
        Err("The rDesk host service is only available on Windows.".to_string())
    }

    pub async fn set_config(&self, _config: UiConfig) -> Result<(UiConfig, bool), String> {
        Err("The rDesk host service is only available on Windows.".to_string())
    }

    pub async fn restart(&self) -> Result<(), String> {
        Err("The rDesk host service is only available on Windows.".to_string())
    }

    pub async fn install_update_now(&self) -> Result<(), String> {
        Err("The rDesk host service is only available on Windows.".to_string())
    }
}

pub fn service_host_status(status: &ServiceStatus) -> HostStatus {
    HostStatus {
        running: true,
        port: status.port,
        connected: status.session_active,
        peer: status.peer.clone(),
        fps: status.fps,
        kbps: status.kbps,
        width: status.width,
        height: status.height,
        monitor: format!("Display {}", status.monitor + 1),
        allow_input: status.allow_input,
        relay: status.relay,
    }
}
