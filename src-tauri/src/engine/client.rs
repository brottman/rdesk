use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::json;
use std::net::SocketAddr;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{interval_at, timeout, Instant, MissedTickBehavior};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::accept_hdr_async;
use tokio_util::sync::CancellationToken;

use crate::config::DEFAULT_HOST_PORT;
use crate::engine::crypto::{self, ChannelCrypto, KIND_FRAME, KIND_JSON, KIND_VIDEO};
use crate::engine::protocol::{CaptureSettings, ClientMsg, ServerMsg};
use crate::engine::relay::{self, RelayConfig};
use crate::engine::BoxedIo;
use crate::engine::discovery;
use crate::state::{AppState, ApprovalWaiting, PendingPassword};
use crate::util;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    Password,
    Approval,
}

impl AuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Approval => "approval",
        }
    }
}

impl std::str::FromStr for AuthMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "password" => Ok(Self::Password),
            "approval" => Ok(Self::Approval),
            other => Err(format!("Unknown authentication mode: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHello {
    pub host_id: String,
    pub hostname: String,
    pub width: u32,
    pub height: u32,
    pub monitor: String,
    pub session_id: String,
    pub input_enabled: bool,
    pub fit_display: bool,
    pub secure_login: bool,
    pub sas: bool,
    pub clipboard: bool,
    pub host_version: String,
    pub resume_token: String,
    /// The host supports file transfer acks and pause/resume.
    pub file_transfer_v2: bool,
    /// The host supports larger chunks and batched transfer messages.
    pub file_transfer_v3: bool,
    /// Remote CLI name ("PowerShell" or "bash"), empty when unsupported.
    pub shell: String,
    /// The host accepts sessionless tool connections (files and CLI).
    pub tools: bool,
}

pub struct Prepared {
    pub read: ReadHalf<BoxedIo>,
    pub write: WriteHalf<BoxedIo>,
    pub channel: ChannelCrypto,
    pub hello: RemoteHello,
    pub addr: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactInfo {
    pub host_id: String,
    pub hostname: String,
    pub address: String,
    pub port: u16,
    /// Local ARP MAC of the resolved direct address, for Wake-on-LAN.
    pub mac: Option<String>,
}

#[derive(Debug)]
enum Route {
    Direct { host: String, port: u16 },
    Relay { id: String },
}

struct ResolvedTarget {
    route: Route,
    id: Option<String>,
    hostname: Option<String>,
}

/// Resolve a target, connect, and read the host's unauthenticated challenge
/// offer. This confirms the machine is reachable and speaks rDesk without
/// asking for, sending, or checking a password.
pub async fn contact(
    target: &str,
    discovery_port: u16,
    local_id: &str,
    relay: Option<&RelayConfig>,
) -> Result<ContactInfo, String> {
    let target = util::sanitize_target(target)
        .ok_or_else(|| "Enter a valid device ID or address".to_string())?;
    let resolved = resolve_target(&target, discovery_port, Some(local_id), relay).await?;

    let (address, port) = match &resolved.route {
        Route::Direct { host, port } => {
            let mut stream = open_direct(host, *port).await?;
            let result = timeout(Duration::from_secs(6), crypto::read_intro(&mut stream)).await;
            match result {
                Ok(Ok(_intro)) => {}
                Ok(Err(err)) => {
                    return Err(format!(
                        "The device did not respond as an rDesk host: {err}"
                    ))
                }
                Err(_) => {
                    return Err(
                        "The device did not answer the contact request in time".to_string()
                    )
                }
            }
            (format!("{host}:{port}"), *port)
        }
        Route::Relay { id } => {
            let cfg = relay
                .ok_or_else(|| "The relay is not configured on this device".to_string())?;
            relay::probe(cfg, id).await?;
            (format!("relay:{id}"), 0)
        }
    };

    Ok(ContactInfo {
        host_id: resolved.id.clone().unwrap_or_default(),
        hostname: resolved
            .hostname
            .clone()
            .unwrap_or_else(|| target.clone()),
        address,
        port,
        mac: None,
    })
}

pub async fn connect(
    target: &str,
    password: &str,
    mode: AuthMode,
    resume_token: Option<&str>,
    discovery_port: u16,
    local_id: &str,
    app: &AppHandle,
    local_hostname: &str,
    relay: Option<&RelayConfig>,
) -> Result<Prepared, String> {
    let target = util::sanitize_target(target)
        .ok_or_else(|| "Enter a valid device ID or address".to_string())?;
    let resolved = resolve_target(&target, discovery_port, Some(local_id), relay).await?;
    let mut token = resume_token.map(str::trim).filter(|value| !value.is_empty());
    loop {
        if let Some(prepared) = connect_once(
            &resolved,
            relay,
            &target,
            password,
            mode,
            token,
            app,
            local_hostname,
        )
        .await?
        {
            return Ok(prepared);
        }
        // The host rejected the resume token (expired or password changed).
        // Fall back to the normal password/approval flow on a fresh connection.
        token = None;
    }
}

/// Authenticate with a host, send one sessionless command, and read its
/// reply. Used for viewer-requested remote updates and machine restarts.
async fn remote_command(
    target: &str,
    password: &str,
    discovery_port: u16,
    local_id: &str,
    app: &AppHandle,
    local_hostname: &str,
    relay: Option<&RelayConfig>,
    command: ClientMsg,
    action: &str,
) -> Result<ServerMsg, String> {
    let mode = if password.is_empty() {
        AuthMode::Approval
    } else {
        AuthMode::Password
    };
    let prepared = connect(
        target,
        password,
        mode,
        None,
        discovery_port,
        local_id,
        app,
        local_hostname,
        relay,
    )
    .await?;
    let Prepared {
        mut read,
        mut write,
        channel,
        ..
    } = prepared;
    send_client_message(&mut write, &channel, &command).await?;
    timeout(
        Duration::from_secs(20),
        read_server_message(&mut read, &channel),
    )
    .await
    .map_err(|_| format!("The host did not answer the {action} request in time"))?
    .map_err(|err| format!("Could not read the {action} answer: {err}"))
}

/// Ask a host to update immediately without opening a screen session. The
/// normal connection handshake authenticates the request, then `RemoteUpdate`
/// is sent instead of `Start`; the host answers with `UpdateResult` and closes.
pub async fn remote_update(
    target: &str,
    password: &str,
    discovery_port: u16,
    local_id: &str,
    app: &AppHandle,
    local_hostname: &str,
    relay: Option<&RelayConfig>,
) -> Result<String, String> {
    let reply = remote_command(
        target,
        password,
        discovery_port,
        local_id,
        app,
        local_hostname,
        relay,
        ClientMsg::RemoteUpdate,
        "update",
    )
    .await?;
    match reply {
        ServerMsg::UpdateResult { ok, message } => {
            if ok {
                Ok(if message.is_empty() {
                    "Host update started".to_string()
                } else {
                    message
                })
            } else {
                Err(if message.is_empty() {
                    "The host refused the update request".to_string()
                } else {
                    message
                })
            }
        }
        other => Err(format!(
            "The host sent an unexpected reply: {}",
            server_message_label(&other)
        )),
    }
}

/// Ask a host to restart the machine immediately without opening a screen
/// session. Authentication is the same as a normal viewer connection; the
/// host answers with `RestartResult` and closes the connection.
pub async fn remote_restart(
    target: &str,
    password: &str,
    discovery_port: u16,
    local_id: &str,
    app: &AppHandle,
    local_hostname: &str,
    relay: Option<&RelayConfig>,
) -> Result<String, String> {
    let reply = remote_command(
        target,
        password,
        discovery_port,
        local_id,
        app,
        local_hostname,
        relay,
        ClientMsg::RemoteRestart,
        "restart",
    )
    .await?;
    match reply {
        ServerMsg::RestartResult { ok, message } => {
            if ok {
                Ok(if message.is_empty() {
                    "Machine restart requested".to_string()
                } else {
                    message
                })
            } else {
                Err(if message.is_empty() {
                    "The host refused the restart request".to_string()
                } else {
                    message
                })
            }
        }
        other => Err(format!(
            "The host sent an unexpected reply: {}",
            server_message_label(&other)
        )),
    }
}

/// Ask a Windows host service to scan, download, and install Windows updates
/// without opening a screen session. The host answers with
/// `WindowsUpdateResult` and closes the connection.
pub async fn remote_windows_update(
    target: &str,
    password: &str,
    discovery_port: u16,
    local_id: &str,
    app: &AppHandle,
    local_hostname: &str,
    relay: Option<&RelayConfig>,
) -> Result<String, String> {
    let reply = remote_command(
        target,
        password,
        discovery_port,
        local_id,
        app,
        local_hostname,
        relay,
        ClientMsg::RemoteWindowsUpdate,
        "Windows Update",
    )
    .await?;
    match reply {
        ServerMsg::WindowsUpdateResult { ok, message } => {
            if ok {
                Ok(if message.is_empty() {
                    "Windows Update started".to_string()
                } else {
                    message
                })
            } else {
                Err(if message.is_empty() {
                    "The host refused the Windows Update request".to_string()
                } else {
                    message
                })
            }
        }
        other => Err(format!(
            "The host sent an unexpected reply: {}",
            server_message_label(&other)
        )),
    }
}

async fn connect_once(
    resolved: &ResolvedTarget,
    relay: Option<&RelayConfig>,
    target: &str,
    password: &str,
    mode: AuthMode,
    resume_token: Option<&str>,
    app: &AppHandle,
    local_hostname: &str,
) -> Result<Option<Prepared>, String> {
    let (io, peer_label) = open_connection(resolved, relay).await?;
    let (mut read, mut write) = tokio::io::split(io);

    let intro = match timeout(Duration::from_secs(8), crypto::read_intro(&mut read)).await {
        Ok(Ok(intro)) => intro,
        Ok(Err(err)) => return Err(format!("Remote device intro failed: {err}")),
        Err(_) => return Err("Remote device did not answer in time".to_string()),
    };

    let key = if let Some(token) = resume_token {
        match timeout(
            Duration::from_secs(12),
            crypto::resume_viewer_finish(&mut read, &mut write, &intro, token),
        )
        .await
        {
            Ok(Ok(key)) => key,
            Ok(Err(crypto::CryptoError::Authentication)) => return Ok(None),
            Ok(Err(err)) => {
                return Err(format!("Could not resume the remote session: {err}"))
            }
            Err(_) => return Err("Session resume timed out".to_string()),
        }
    } else {
        match mode {
            AuthMode::Password => {
                match timeout(
                    Duration::from_secs(12),
                    crypto::password_viewer_finish(&mut write, password, &intro),
                )
                .await
                {
                    Ok(Ok(key)) => key,
                    Ok(Err(err)) => {
                        return Err(format!(
                            "Could not authenticate with the remote device: {err}"
                        ))
                    }
                    Err(_) => return Err("Authentication timed out".to_string()),
                }
            }
            AuthMode::Approval => {
                let keys = match timeout(
                    Duration::from_secs(15),
                    crypto::approval_viewer_finish(&mut read, &mut write, &intro),
                )
                .await
                {
                    Ok(Ok(keys)) => keys,
                    Ok(Err(err)) => {
                        return Err(format!(
                            "Could not establish the approval channel: {err}"
                        ))
                    }
                    Err(_) => return Err("Approval key exchange timed out".to_string()),
                };
                let channel = ChannelCrypto::new(&keys.key);
                let _ = app.emit(
                    "approval-waiting",
                    ApprovalWaiting {
                        code: keys.code,
                        peer: target.to_string(),
                        address: peer_label.clone(),
                    },
                );
                let password_proof = if password.is_empty() {
                    None
                } else {
                    Some(BASE64.encode(crypto::password_proof(password, &intro)))
                };
                let request = ClientMsg::RequestAccess {
                    name: util::sanitize_label(local_hostname, 64),
                    password_proof,
                };
                let data = serde_json::to_vec(&request)
                    .map_err(|e| format!("Could not encode the access request: {e}"))?;
                timeout(
                    Duration::from_secs(8),
                    crypto::write_record(&mut write, &channel, KIND_JSON, &data),
                )
                .await
                .map_err(|_| "Could not send the access request in time".to_string())?
                .map_err(|e| format!("Could not send the access request: {e}"))?;

                // While the host prompt is open, a password typed in the viewer is
                // written over this same authenticated stream by `submit_password`.
                {
                    let state = app.state::<AppState>();
                    *state.pending_password.lock().await = Some(PendingPassword {
                        write,
                        channel: channel.clone(),
                        intro,
                    });
                }

                let decision = timeout(
                    Duration::from_secs(70),
                    read_server_message(&mut read, &channel),
                )
                .await;
                let pending = {
                    let state = app.state::<AppState>();
                    let mut guard = state.pending_password.lock().await;
                    guard.take()
                };
                let Some(pending) = pending else {
                    return Err("The password channel is no longer available".to_string());
                };
                write = pending.write;

                match decision {
                    Ok(Ok(ServerMsg::AccessDecision { accepted, reason })) => {
                        if !accepted {
                            return Err(if reason.is_empty() {
                                "The target machine declined the connection".to_string()
                            } else {
                                reason
                            });
                        }
                    }
                    Ok(Ok(other)) => {
                        return Err(format!(
                            "Remote device sent an unexpected response: {}",
                            server_message_label(&other)
                        ))
                    }
                    Ok(Err(err)) => return Err(format!("Approval request failed: {err}")),
                    Err(_) => {
                        return Err(
                            "The target machine did not answer the access request".to_string()
                        )
                    }
                }
                keys.key
            }
        }
    };
    let channel = ChannelCrypto::new(&key);

    let hello = match timeout(
        Duration::from_secs(8),
        read_server_message(&mut read, &channel),
    )
    .await
    {
        Ok(Ok(ServerMsg::Hello {
            host_id,
            hostname,
            width,
            height,
            monitor,
            session_id,
            input_enabled,
            fit_display,
            secure_login,
            sas,
            clipboard,
            host_version,
            resume_token,
            file_transfer_v2,
            file_transfer_v3,
            shell,
            tools,
        })) => RemoteHello {
            host_id: if host_id.is_empty() {
                target.to_string()
            } else {
                host_id
            },
            hostname,
            width,
            height,
            monitor,
            session_id,
            input_enabled,
            fit_display,
            secure_login,
            sas,
            clipboard,
            host_version,
            resume_token,
            file_transfer_v2,
            file_transfer_v3,
            shell,
            tools,
        },
        Ok(Ok(other)) => {
            return Err(format!(
                "Remote device sent an unexpected greeting: {}",
                server_message_label(&other)
            ))
        }
        Ok(Err(crypto::CryptoError::Io(_))) => {
            return Err(
                "The remote device rejected the password or closed the connection".to_string(),
            )
        }
        Ok(Err(err)) => return Err(format!("Could not read the remote greeting: {err}")),
        Err(_) => return Err("Remote device did not send a greeting in time".to_string()),
    };

    Ok(Some(Prepared {
        read,
        write,
        channel,
        hello,
        addr: peer_label,
    }))
}

async fn open_direct(host: &str, port: u16) -> Result<TcpStream, String> {    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("Could not resolve {host}:{port}: {e}"))?
        .collect();
    if addresses.is_empty() {
        return Err(format!("No address found for {host}:{port}"));
    }

    let mut last_error = String::new();
    for addr in addresses {
        match timeout(Duration::from_secs(5), TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(err)) => last_error = format!("{addr}: {err}"),
            Err(_) => last_error = format!("{addr}: connection timed out"),
        }
    }
    Err(if last_error.is_empty() {
        format!("Could not connect to {host}:{port}")
    } else {
        format!("Could not connect to {host}:{port} ({last_error})")
    })
}

/// Split `host:port` from a relay registration.
fn split_address(address: &str) -> Option<(String, u16)> {
    let (host, port) = address.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    if host.is_empty() || port < 1024 {
        return None;
    }
    Some((host.to_string(), port))
}

/// Prefer Tailscale (100.64/10) over LAN addresses when LAN discovery failed:
/// a remote viewer usually cannot reach the host's private LAN address.
fn ordered_direct_addrs(addrs: &[String]) -> Vec<String> {
    let mut ordered = addrs.to_vec();
    ordered.sort_by_key(|address| {
        let host = address
            .rsplit_once(':')
            .map(|(host, _)| host)
            .unwrap_or(address);
        let tail = host
            .parse::<std::net::Ipv4Addr>()
            .map(|ip| {
                let octets = ip.octets();
                octets[0] == 100 && (64..=127).contains(&octets[1])
            })
            .unwrap_or(false);
        !tail
    });
    ordered
}

/// Quick TCP reachability check before committing to a direct route.
async fn probe_direct(host: &str, port: u16) -> bool {
    match timeout(Duration::from_millis(700), TcpStream::connect((host, port))).await {
        Ok(Ok(stream)) => {
            let _ = stream.set_nodelay(true);
            true
        }
        _ => false,
    }
}

async fn open_connection(
    resolved: &ResolvedTarget,
    relay: Option<&RelayConfig>,
) -> Result<(BoxedIo, String), String> {
    match &resolved.route {
        Route::Direct { host, port } => {
            let stream = open_direct(host, *port).await?;
            Ok((Box::new(stream), format!("{host}:{port}")))
        }
        Route::Relay { id } => {
            let cfg = relay
                .ok_or_else(|| "The relay is not configured on this device".to_string())?;
            let stream = relay::connect(cfg, id).await?;
            Ok((Box::new(stream), format!("{id} via relay")))
        }
    }
}

async fn resolve_target(
    target: &str,
    discovery_port: u16,
    exclude_id: Option<&str>,
    relay: Option<&RelayConfig>,
) -> Result<ResolvedTarget, String> {
    if let Some(id) = util::normalize_id(target) {
        let lan = discovery::discover(2600, discovery_port, exclude_id).await;

        if let Ok(peers) = lan {
            if let Some(peer) = peers.into_iter().find(|peer| peer.id == id) {
                return Ok(ResolvedTarget {
                    route: Route::Direct {
                        host: peer.ip,
                        port: peer.port,
                    },
                    id: Some(peer.id),
                    hostname: Some(peer.hostname),
                });
            }
        }

        if let Some(cfg) = relay {
            // The relay registration carries the host's LAN/VPN addresses.
            // Try those before paying the relay round trip; this is what makes
            // a Tailscale-connected viewer skip the relay entirely. Bound the
            // lookup so an unreachable relay cannot stall the connect.
            let devices = tokio::time::timeout(
                Duration::from_secs(3),
                relay::list_devices(cfg),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
            if let Some(device) = devices.into_iter().find(|device| device.id == id) {
                for address in ordered_direct_addrs(&device.addrs) {
                    if let Some((host, port)) = split_address(&address) {
                        if probe_direct(&host, port).await {
                            return Ok(ResolvedTarget {
                                route: Route::Direct { host, port },
                                id: Some(id),
                                hostname: Some(device.name),
                            });
                        }
                    }
                }
            }
            return Ok(ResolvedTarget {
                route: Route::Relay { id: id.clone() },
                id: Some(id),
                hostname: None,
            });
        }

        return Err(
            "Device not found on the local network, and no relay server is configured. Check that rDesk is running there, enter its IP:port, or set up a relay in Settings."
                .to_string(),
        );
    }

    if let Some(id) = target
        .strip_prefix("relay:")
        .and_then(util::normalize_id)
    {
        if relay.is_none() {
            return Err(
                "This session goes through a relay, but no relay server is configured on this device."
                    .to_string(),
            );
        }
        return Ok(ResolvedTarget {
            route: Route::Relay { id: id.clone() },
            id: Some(id),
            hostname: None,
        });
    }

    if let Some((host, port)) = target.rsplit_once(':') {
        if !host.is_empty() && !host.contains(':') {
            let port = port
                .parse::<u16>()
                .map_err(|_| "The port in the address is not valid".to_string())?;
            if port < 1024 {
                return Err("The port must be between 1024 and 65535".to_string());
            }
            return Ok(ResolvedTarget {
                route: Route::Direct {
                    host: host.to_string(),
                    port,
                },
                id: None,
                hostname: None,
            });
        }
    }
    Ok(ResolvedTarget {
        route: Route::Direct {
            host: target.to_string(),
            port: DEFAULT_HOST_PORT,
        },
        id: None,
        hostname: None,
    })
}

/// Write a password proof over an approval stream whose host prompt is still
/// open. Called by the viewer UI while the password field is visible.
pub async fn submit_password(app: &AppHandle, password: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut guard = state.pending_password.lock().await;
    let Some(pending) = guard.as_mut() else {
        return Err("No connection is waiting for a password.".to_string());
    };
    let proof = BASE64.encode(crypto::password_proof(password, &pending.intro));
    send_client_message(
        &mut pending.write,
        &pending.channel,
        &ClientMsg::PasswordProof { proof },
    )
    .await
}

#[derive(Debug)]
enum WsOut {
    Json(String),
    Close(String),
}

pub async fn run(
    prepared: Prepared,
    listener: TcpListener,
    token: String,
    settings: CaptureSettings,
    local_hostname: String,
    cancel: CancellationToken,
    tools_only: bool,
) -> Result<(), String> {
    let Prepared {
        mut read,
        mut write,
        channel,
        hello,
        ..
    } = prepared;

    let expected_token = format!("token={token}");
    let callback = move |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        let valid = request
            .uri()
            .query()
            .map(|query| query.split('&').any(|part| part == expected_token))
            .unwrap_or(false);
        if valid {
            Ok(response)
        } else {
            Err(ErrorResponse::new(Some(
                "Invalid or missing local session token".to_string(),
            )))
        }
    };

    let accept = async {
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|e| format!("Could not accept the viewer window: {e}"))?;
        // Pointer moves are tiny messages; Nagle would batch them behind a
        // delayed ACK and add tens of milliseconds to every input event.
        let _ = stream.set_nodelay(true);
        accept_hdr_async(stream, callback)
            .await
            .map_err(|e| format!("Could not establish the local viewer link: {e}"))
    };
    let ws = timeout(Duration::from_secs(25), accept)
        .await
        .map_err(|_| "The viewer window did not connect to the local stream in time".to_string())??;

    let (mut ws_sink, mut ws_stream) = ws.split();
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<WsOut>();
    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(8);
    let (fail_tx, mut fail_rx) = mpsc::unbounded_channel::<String>();

    // `read_record` is not cancellation safe. Keeping it in the select loop
    // below means any local viewer message (a mouse move, key press, or ping)
    // can cancel a partially read record and desynchronize the stream. Read in
    // a dedicated task instead and hand complete records to the loop.
    let (record_tx, mut record_rx) =
        mpsc::channel::<Result<(u8, Vec<u8>), crypto::CryptoError>>(4);
    let reader_crypto = channel.clone();
    let reader_task = tokio::spawn(async move {
        loop {
            match crypto::read_record(&mut read, &reader_crypto).await {
                Ok(record) => {
                    if record_tx.send(Ok(record)).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = record_tx.send(Err(err)).await;
                    break;
                }
            }
        }
    });

    let _ = ctrl_tx.send(WsOut::Json(
        json!({
            "type": "hello",
            "hostId": hello.host_id,
            "hostname": hello.hostname,
            "width": hello.width,
            "height": hello.height,
            "monitor": hello.monitor,
            "sessionId": hello.session_id,
            "inputEnabled": hello.input_enabled,
            "fitDisplay": hello.fit_display,
            "secureLogin": hello.secure_login,
            "sas": hello.sas,
            "clipboard": hello.clipboard,
            "hostVersion": hello.host_version,
            "resumeToken": hello.resume_token,
            "fileTransferV2": hello.file_transfer_v2,
            "fileTransferV3": hello.file_transfer_v3,
            "shell": hello.shell,
            "tools": hello.tools,
        })
        .to_string(),
    ));

    if tools_only {
        send_client_message(&mut write, &channel, &ClientMsg::OpenTools).await?;
    } else {
        let start = ClientMsg::Start {
            fps: settings.fps,
            quality: settings.quality,
            max_width: settings.max_width,
            name: util::sanitize_label(&local_hostname, 64),
            cursor: true,
            partial: true,
            video: true,
            file_v2: true,
            file_v3: hello.file_transfer_v3,
        };
        send_client_message(&mut write, &channel, &start).await?;
    }

    let writer_cancel = cancel.clone();
    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = writer_cancel.cancelled() => break,
                Some(out) = ctrl_rx.recv() => {
                    match out {
                        WsOut::Json(text) => {
                            if ws_sink.send(Message::Text(text.into())).await.is_err() {
                                let _ = fail_tx.send("The viewer window closed the stream".to_string());
                                break;
                            }
                        }
                        WsOut::Close(reason) => {
                            let _ = ws_sink.send(Message::Text(json!({
                                "type": "closed",
                                "reason": reason,
                            }).to_string().into())).await;
                            let _ = ws_sink.close().await;
                            break;
                        }
                    }
                }
                Some(frame) = frame_rx.recv() => {
                    if ws_sink.send(Message::Binary(frame.into())).await.is_err() {
                        let _ = fail_tx.send("The viewer window closed the stream".to_string());
                        break;
                    }
                }
                else => break,
            }
        }
    });

    let mut ping_timer = interval_at(
        Instant::now() + Duration::from_secs(2),
        Duration::from_secs(2),
    );
    ping_timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    // A half-open connection can keep both sockets "open" while nothing gets
    // through. Once the host has proved it answers pings, treat a long gap as
    // a dead link so the viewer reconnects instead of showing a frozen image.
    let mut last_pong_at = Instant::now();
    let mut saw_pong = false;

    let mut end_reason = "The remote session ended".to_string();
    let result: Result<(), String> = loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                end_reason = "Disconnected".to_string();
                break Ok(());
            }
            Some(error) = fail_rx.recv() => {
                end_reason = error.clone();
                break Err(error);
            }
            _ = ping_timer.tick() => {
                if saw_pong && last_pong_at.elapsed() >= Duration::from_secs(15) {
                    end_reason = "The remote host stopped responding".to_string();
                    break Err(end_reason.clone());
                }
                let ping = ClientMsg::Ping { stamp: util::now_ms() };
                if send_client_message(&mut write, &channel, &ping).await.is_err() {
                    end_reason = "The remote host is unreachable".to_string();
                    break Err(end_reason.clone());
                }
            }
            message = ws_stream.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(message) = serde_json::from_str::<ClientMsg>(&text) {
                            if send_client_message(&mut write, &channel, &message).await.is_err() {
                                end_reason = "The remote host is unreachable".to_string();
                                break Err(end_reason.clone());
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        end_reason = "Disconnected".to_string();
                        break Ok(());
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        end_reason = format!("The viewer window connection failed: {err}");
                        break Err(end_reason.clone());
                    }
                }
            }
            record = record_rx.recv() => {
                match record {
                    Some(Ok((KIND_FRAME, jpeg))) => {
                        let _ = frame_tx.try_send(jpeg);
                    }
                    Some(Ok((KIND_VIDEO, video))) => {
                        if frame_tx.try_send(video).is_err() {
                            // Dropping an encoded frame breaks the H.264
                            // reference chain; ask the host for an IDR and tell
                            // the viewer to discard deltas until it arrives.
                            let _ = ctrl_tx.send(WsOut::Json(
                                json!({ "type": "video_gap" }).to_string(),
                            ));
                            let _ = send_client_message(
                                &mut write,
                                &channel,
                                &ClientMsg::RequestKeyframe,
                            )
                            .await;
                        }
                    }
                    Some(Ok((KIND_JSON, data))) => {
                        match serde_json::from_slice::<ServerMsg>(&data) {
                            Ok(ServerMsg::Stats { fps, kbps, width, height, input_enabled, capture_ms, encode_ms, secure }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "stats",
                                    "fps": fps,
                                    "kbps": kbps,
                                    "width": width,
                                    "height": height,
                                    "inputEnabled": input_enabled,
                                    "captureMs": capture_ms,
                                    "encodeMs": encode_ms,
                                    "secure": secure,
                                }).to_string()));
                            }
                            Ok(ServerMsg::InputState { enabled }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "input_state",
                                    "enabled": enabled,
                                }).to_string()));
                            }
                            Ok(ServerMsg::CursorMode { enabled }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "cursor_mode",
                                    "enabled": enabled,
                                }).to_string()));
                            }
                            Ok(ServerMsg::StreamMode { partial }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "stream_mode",
                                    "partial": partial,
                                }).to_string()));
                            }
                            Ok(ServerMsg::VideoMode { enabled, codec, width, height, generation }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "video_mode",
                                    "enabled": enabled,
                                    "codec": codec,
                                    "width": width,
                                    "height": height,
                                    "generation": generation,
                                }).to_string()));
                            }
                            Ok(ServerMsg::Displays { displays, selected }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "displays",
                                    "displays": displays,
                                    "selected": selected,
                                }).to_string()));
                            }
                            Ok(ServerMsg::Cursor { shape }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "cursor",
                                    "shape": shape,
                                }).to_string()));
                            }
                            Ok(ServerMsg::AccessDecision { .. }) => {}
                            Ok(ServerMsg::Pong { t }) => {
                                saw_pong = true;
                                last_pong_at = Instant::now();
                                let rtt = util::now_ms().saturating_sub(t);
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "latency",
                                    "ms": rtt,
                                }).to_string()));
                            }
                            Ok(ServerMsg::Info { message }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "info",
                                    "message": message,
                                }).to_string()));
                            }
                            Ok(ServerMsg::UpdateResult { ok, message }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "update_result",
                                    "ok": ok,
                                    "message": message,
                                }).to_string()));
                            }
                            Ok(ServerMsg::RestartResult { ok, message }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "restart_result",
                                    "ok": ok,
                                    "message": message,
                                }).to_string()));
                            }
                            Ok(ServerMsg::WindowsUpdateResult { ok, message }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "windows_update_result",
                                    "ok": ok,
                                    "message": message,
                                }).to_string()));
                            }
                            Ok(ServerMsg::ShellStarted { shell }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "shell_started",
                                    "shell": shell,
                                }).to_string()));
                            }
                            Ok(ServerMsg::ShellOutput { data }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "shell_output",
                                    "data": data,
                                }).to_string()));
                            }
                            Ok(ServerMsg::ShellExited { message }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "shell_exited",
                                    "message": message,
                                }).to_string()));
                            }
                            Ok(ServerMsg::Clipboard { text }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "clipboard",
                                    "text": text,
                                }).to_string()));
                            }
                            Ok(ServerMsg::FileList { path, home, drives, entries, error }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "file_list",
                                    "path": path,
                                    "home": home,
                                    "drives": drives,
                                    "entries": entries,
                                    "error": error,
                                }).to_string()));
                            }
                            Ok(ServerMsg::FileStart { transfer_id, name, size }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "file_start",
                                    "transferId": transfer_id,
                                    "name": name,
                                    "size": size,
                                }).to_string()));
                            }
                            Ok(ServerMsg::FileChunk { transfer_id, data }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "file_chunk",
                                    "transferId": transfer_id,
                                    "data": data,
                                }).to_string()));
                            }
                            Ok(ServerMsg::FileChunks { transfer_id, chunks }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "file_chunks",
                                    "transferId": transfer_id,
                                    "chunks": chunks,
                                }).to_string()));
                            }
                            Ok(ServerMsg::FileDone { transfer_id, error }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "file_done",
                                    "transferId": transfer_id,
                                    "error": error,
                                }).to_string()));
                            }
                            Ok(ServerMsg::FileOpDone { error }) => {
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "file_op_done",
                                    "error": error,
                                }).to_string()));
                            }
                            Ok(ServerMsg::Error { message }) => {
                                end_reason = message.clone();
                                let _ = ctrl_tx.send(WsOut::Json(json!({
                                    "type": "error",
                                    "message": message,
                                }).to_string()));
                                break Err(end_reason.clone());
                            }
                            Ok(ServerMsg::Bye { reason }) => {
                                end_reason = if reason.is_empty() { end_reason } else { reason };
                                break Ok(());
                            }
                            Ok(ServerMsg::Hello { .. }) => {}
                            Ok(ServerMsg::Unknown) => {}
                            Err(err) => {
                                end_reason = format!("Invalid message from the remote device: {err}");
                                break Err(end_reason.clone());
                            }
                        }
                    }
                    Some(Ok((_, _))) => {}
                    Some(Err(crypto::CryptoError::Io(_))) | None => {
                        end_reason = "The remote host closed the connection".to_string();
                        break Err(end_reason.clone());
                    }
                    Some(Err(err)) => {
                        end_reason = format!("Remote session error: {err}");
                        break Err(end_reason.clone());
                    }
                }
            }
        }
    };

    reader_task.abort();
    let _ = ctrl_tx.send(WsOut::Close(end_reason.clone()));
    tokio::time::sleep(Duration::from_millis(80)).await;
    writer_task.abort();
    let _ = timeout(
        Duration::from_millis(400),
        send_client_message(&mut write, &channel, &ClientMsg::Bye),
    )
    .await;

    result
}

async fn read_server_message(
    reader: &mut ReadHalf<BoxedIo>,
    channel: &ChannelCrypto,
) -> Result<ServerMsg, crypto::CryptoError> {
    loop {
        let (kind, data) = crypto::read_record(reader, channel).await?;
        if kind == KIND_JSON {
            return serde_json::from_slice(&data).map_err(|err| {
                crypto::CryptoError::Protocol(format!("invalid server message: {err}"))
            });
        }
    }
}

async fn send_client_message(
    writer: &mut WriteHalf<BoxedIo>,
    channel: &ChannelCrypto,
    message: &ClientMsg,
) -> Result<(), String> {
    let data = serde_json::to_vec(message).map_err(|e| format!("Could not encode command: {e}"))?;
    crypto::write_record(writer, channel, KIND_JSON, &data)
        .await
        .map_err(|e| format!("Could not send command to the remote device: {e}"))
}

fn server_message_label(message: &ServerMsg) -> &'static str {
    match message {
        ServerMsg::Hello { .. } => "hello",
        ServerMsg::Stats { .. } => "stats",
        ServerMsg::InputState { .. } => "input state",
        ServerMsg::CursorMode { .. } => "cursor mode",
        ServerMsg::StreamMode { .. } => "stream mode",
        ServerMsg::VideoMode { .. } => "video mode",
        ServerMsg::Displays { .. } => "displays",
        ServerMsg::Cursor { .. } => "cursor",
        ServerMsg::Pong { .. } => "pong",
        ServerMsg::AccessDecision { .. } => "access decision",
        ServerMsg::Info { .. } => "info",
        ServerMsg::UpdateResult { .. } => "update result",
        ServerMsg::RestartResult { .. } => "restart result",
        ServerMsg::WindowsUpdateResult { .. } => "Windows Update result",
        ServerMsg::ShellStarted { .. } => "shell started",
        ServerMsg::ShellOutput { .. } => "shell output",
        ServerMsg::ShellExited { .. } => "shell exited",
        ServerMsg::Clipboard { .. } => "clipboard",
        ServerMsg::FileList { .. } => "file list",
        ServerMsg::FileStart { .. } => "file start",
        ServerMsg::FileChunk { .. } => "file chunk",
        ServerMsg::FileChunks { .. } => "file chunks",
        ServerMsg::FileDone { .. } => "file done",
        ServerMsg::FileOpDone { .. } => "file operation",
        ServerMsg::Error { .. } => "error",
        ServerMsg::Bye { .. } => "bye",
        ServerMsg::Unknown => "unknown",
    }
}


