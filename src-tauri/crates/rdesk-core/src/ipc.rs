//! IPC between the rDesk service and the session agent.
//!
//! The service owns the network listener and named pipes. A viewer's accepted
//! stream is proxied byte-for-byte to the agent, which runs the normal host
//! session over the pipe.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};

pub const HOST_PIPE: &str = r"\\.\pipe\rdesk-host";
pub const UI_PIPE: &str = r"\\.\pipe\rdesk-ui";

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
    pub hostname: String,
    pub monitor: usize,
    pub allow_input: bool,
    pub peer: String,
}
