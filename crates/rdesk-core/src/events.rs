//! Boundary between the host session engine and whatever owns it.
//!
//! The desktop app implements these traits with UI events and shared state.
//! The service agent implements the same traits over its IPC pipe, so
//! `host::session` can run in either place without knowing about the UI.

use tokio::sync::oneshot;

#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub request_id: String,
    pub peer: String,
    pub name: String,
    pub code: String,
}

/// Presence-overlay updates for host shells that draw their own notice outside
/// the main window (the Windows session agent and the desktop app). The banner
/// is only shown while a viewer has normal, controlling access; view-only
/// sessions stay silent.
#[derive(Debug, Clone)]
pub enum HostIndicatorUpdate {
    Active {
        /// Hostname of the connected viewer device, shown in the host banner.
        device: String,
    },
    Peer {
        device: String,
    },
    Hidden,
}

#[derive(Debug, Clone)]
pub enum HostStatusUpdate {
    Connected {
        peer: String,
        monitor: String,
        allow_input: bool,
    },
    Stats {
        fps: f32,
        kbps: f32,
        width: u32,
        height: u32,
        allow_input: bool,
    },
    Peer {
        label: String,
    },
    Disconnected {
        allow_input: bool,
    },
    Stopped,
}

pub trait HostEvents: Send + Sync + 'static {
    fn log(&self, message: String);

    fn error(&self, message: String);

    fn status(&self, update: HostStatusUpdate);

    /// Optional host-side presence overlay, used when the UI process is not
    /// running (for example the Windows service's console-session agent).
    fn indicator(&self, _update: HostIndicatorUpdate) {}

    /// Publishes an approval prompt and returns the Accept/Deny decision.
    /// Implementations must eventually resolve the receiver, or drop it to deny.
    fn open_approval(&self, request: ApprovalRequest) -> Result<oneshot::Receiver<bool>, String>;

    /// Removes a prompt that is no longer relevant: accepted by password,
    /// timed out, or the viewer disconnected.
    fn close_approval(&self, request_id: &str);

    /// Generates Ctrl+Alt+Del. The desktop app sends it directly (policy 3);
    /// the service agent overrides this and routes it through the service,
    /// which is allowed under the services-only policy (1).
    fn send_sas(&self) -> Result<(), String> {
        crate::sas::send()
    }

    /// Installs the newest release immediately after an authenticated viewer
    /// request. Implementations without self-update support return an error
    /// that is shown to the viewer.
    fn request_update(&self) -> Result<(), String> {
        Err("Remote update is not supported on this host".to_string())
    }

    /// Restarts the machine immediately after an authenticated viewer request.
    /// Implementations without restart support return an error that is shown
    /// to the viewer.
    fn request_restart(&self) -> Result<(), String> {
        Err("Remote restart is not supported on this host".to_string())
    }

    /// Starts a Windows Update scan/download/install pass on a Windows host.
    /// Only the installed SYSTEM service supports this.
    fn request_windows_update(&self) -> Result<String, String> {
        Err("Remote Windows Update is not supported on this host".to_string())
    }
}
