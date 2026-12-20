//! IPC between the rDesk service and the session agent.
//!
//! The service owns the network listener and named pipes. A viewer's accepted
//! stream is proxied byte-for-byte to the agent, which runs the normal host
//! session over the pipe.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};

pub const HOST_PIPE: &str = r"\\.\pipe\rdesk-host";
pub const UI_PIPE: &str = r"\\.\pipe\rdesk-ui";
pub const CONTROL_PIPE: &str = r"\\.\pipe\rdesk-control";

/// State reported to the UI over the UI pipe.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub id: String,
    pub version: String,
    pub port: u16,
    pub agent_connected: bool,
    pub session_active: bool,
    /// True only while a controlling (non-view-only) viewer is active and the
    /// host's "Remote control active" banner should be visible.
    #[serde(default)]
    pub indicator_active: bool,
    pub peer: Option<String>,
    pub monitor: usize,
    pub allow_input: bool,
    pub relay: bool,
    #[serde(default)]
    pub fps: f32,
    #[serde(default)]
    pub kbps: f32,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiConfig {
    pub id: String,
    pub password: String,
    /// Hidden system master password accepted in addition to the host password.
    #[serde(default)]
    pub master_password: String,
    pub host_port: u16,
    pub discovery_port: u16,
    pub monitor_index: usize,
    pub allow_input: bool,
    #[serde(default = "allow_multiple_default")]
    pub allow_multiple_viewers: bool,
    pub relay_url: String,
    pub relay_secret: String,
    /// Retained for config compatibility; updates are manual only for now.
    pub auto_update: bool,
}

fn allow_multiple_default() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum UiRequest {
    Status,
    GetConfig,
    SetConfig {
        request_id: String,
        config: UiConfig,
    },
    SetPassword {
        request_id: String,
        password: String,
    },
    SetMasterPassword {
        request_id: String,
        password: String,
    },
    RestartService {
        request_id: String,
    },
    /// Ask the service to download the newest release and apply it as
    /// SYSTEM (no elevation prompt). Acknowledged immediately; the
    /// installer then replaces this service process.
    InstallUpdate {
        request_id: String,
    },
    RespondApproval {
        request_id: String,
        accepted: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum UiEvent {
    Status { status: ServiceStatus },
    Config { config: UiConfig },
    ConfigSaved {
        request_id: String,
        config: UiConfig,
        restart_required: bool,
    },
    Restarting { request_id: String },
    UpdateInstallStarted { request_id: String },
    PasswordSet { request_id: String, config: UiConfig },
    MasterPasswordSet { request_id: String, config: UiConfig },
    RequestError { request_id: String, message: String },
    ApprovalRequest {
        request_id: String,
        peer: String,
        name: String,
        code: String,
    },
    ApprovalClosed { request_id: String },
    Error { message: String },
}

/// Messages from the session agent to the service over the control pipe.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum AgentControl {
    Hello { pid: u32 },
    Stats {
        fps: f32,
        kbps: f32,
        width: u32,
        height: u32,
        allow_input: bool,
        #[serde(default)]
        view_only: bool,
    },
    /// The primary session toggled its host presence banner.
    Indicator {
        visible: bool,
    },
    ApprovalRequest {
        request_id: String,
        peer: String,
        name: String,
        code: String,
    },
    ApprovalClosed {
        request_id: String,
    },
    /// The viewer asked the host to install the newest release immediately.
    RequestUpdate,
    /// The viewer asked the host to restart the machine immediately.
    RequestRestart,
    /// The viewer requested Ctrl+Alt+Del. The service process can generate SAS
    /// under the services-only policy; the session agent cannot.
    SendSas,
}

/// Messages from the service back to the agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ServiceControl {
    ApprovalDecision { request_id: String, accepted: bool },
    SasResult { ok: bool, message: String },
    /// Live update of the host's "Allow remote input" setting.
    InputEnabled { enabled: bool },
}

/// Reads a newline-terminated JSON line from a pipe. Only used for the short
/// handshake before the raw protocol stream takes over.
pub async fn read_line<R: AsyncRead + Unpin>(reader: &mut R) -> Result<String, String> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = reader
            .read(&mut byte)
            .await
            .map_err(|err| format!("read: {err}"))?;
        if read == 0 {
            return Err("the peer closed the pipe".to_string());
        }
        if byte[0] == b'\n' {
            break;
        }
        buffer.push(byte[0]);
        if buffer.len() > 16 * 1024 {
            return Err("the handshake line is too long".to_string());
        }
    }
    String::from_utf8(buffer).map_err(|err| format!("the handshake is not UTF-8: {err}"))
}

/// First line the agent writes after connecting to the host pipe.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHello {
    pub agent: String,
    pub pid: u32,
}

/// Sent by the service when a viewer has been accepted. Everything after the
/// newline is the rDesk protocol stream.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStart {
    pub id: String,
    pub password: String,
    /// Empty when no hidden master password is configured.
    #[serde(default)]
    pub master_password: String,
    pub hostname: String,
    pub monitor: usize,
    pub allow_input: bool,
    /// Additional viewers beyond the first are forced view-only.
    #[serde(default)]
    pub view_only: bool,
    pub peer: String,
}
