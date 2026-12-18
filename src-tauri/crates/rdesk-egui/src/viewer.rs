//! Direct viewer runtime for the egui app.
//!
//! It opens the normal rDesk encrypted connection (TCP or relay) and streams
//! JPEG frames and input commands directly over channels to the egui UI. There
//! is no local WebSocket bridge or browser canvas in this path.

use std::thread::JoinHandle;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{interval, timeout};
use tokio_util::sync::CancellationToken;

use rdesk_core::crypto::{self, ChannelCrypto, KIND_FRAME, KIND_JSON};
use rdesk_core::io::BoxedIo;
use rdesk_core::protocol::{CaptureSettings, ClientMsg, DisplayInfo, Mods, ServerMsg};
use rdesk_core::relay::{self, RelayDevice};
use rdesk_core::{discovery, util};

use crate::config::EguiConfig;

#[derive(Debug, Clone)]
pub struct ViewerHello {
    pub host_id: String,
    pub hostname: String,
    pub width: u32,
    pub height: u32,
    pub monitor: String,
    pub session_id: String,
    pub host_version: String,
    pub input_enabled: bool,
    pub shell: String,
}

#[derive(Debug)]
pub enum ViewerEvent {
    ApprovalCode(String),
    Hello(ViewerHello),
    Frame(Vec<u8>),
    Stats {
        fps: f32,
        kbps: f32,
        width: u32,
        height: u32,
        input_enabled: bool,
    },
    InputState(bool),
    Displays(Vec<DisplayInfo>, usize),
    Info(String),
    Error(String),
    Closed(String),
}

pub enum ViewerCommand {
    Message(ClientMsg),
}

pub struct ViewerHandle {
    cancel: CancellationToken,
    commands: mpsc::UnboundedSender<ViewerCommand>,
    thread: Option<JoinHandle<()>>, // detached on stop; the runtime exits on cancel
}

impl ViewerHandle {
    pub fn send(&self, msg: ClientMsg) {
        let _ = self.commands.send(ViewerCommand::Message(msg));
    }

    pub fn stop(&mut self) {
        self.cancel.cancel();
        let _ = self.thread.take();
    }
}

impl Drop for ViewerHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub fn start(
    target: String,
    password: String,
    config: EguiConfig,
) -> (ViewerHandle, mpsc::UnboundedReceiver<ViewerEvent>) {
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let thread_cancel = cancel.clone();
    let thread = std::thread::Builder::new()
        .name("rdesk-viewer".to_string())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = event_tx.send(ViewerEvent::Error(format!(
                        "could not start the viewer runtime: {err}"
                    )));
                    return;
                }
            };
            runtime.block_on(async move {
                let result = run_viewer(
                    &target,
                    &password,
                    &config,
                    command_rx,
                    event_tx.clone(),
                    thread_cancel.clone(),
                )
                .await;
                if let Err(err) = result {
                    if !thread_cancel.is_cancelled() {
                        let _ = event_tx.send(ViewerEvent::Error(err));
                    }
                } else if !thread_cancel.is_cancelled() {
                    let _ = event_tx.send(ViewerEvent::Closed("Disconnected".to_string()));
                }
            });
        })
        .ok();
    (
        ViewerHandle {
            cancel,
            commands: command_tx,
            thread,
        },
        event_rx,
    )
}

async fn run_viewer(
    target: &str,
    password: &str,
    config: &EguiConfig,
    mut commands: mpsc::UnboundedReceiver<ViewerCommand>,
    events: mpsc::UnboundedSender<ViewerEvent>,
    cancel: CancellationToken,
) -> Result<(), String> {
    let ViewerConnection {
        mut reader,
        mut writer,
        channel,
        hello,
    } = open_viewer_connection(target, password, config, |code| {
        let _ = events.send(ViewerEvent::ApprovalCode(code));
    })
    .await?;
    let _ = events.send(ViewerEvent::Hello(hello.clone()));
    let _ = events.send(ViewerEvent::InputState(hello.input_enabled));

    let settings = CaptureSettings::preset(&config.viewer_preset);
    let quality = match config.viewer_preset.as_str() {
        "speed" => 52,
        "quality" => 80,
        _ => 62,
    };
    let max_width = match config.viewer_preset.as_str() {
        "quality" => 1920,
        _ => 1600,
    };
    let start = ClientMsg::Start {
        fps: settings.fps,
        quality,
        max_width,
        name: util::sanitize_label(&util::hostname(), 64),
        cursor: false,
        partial: false,
        video: false,
        file_v2: false,
        file_v3: false,
    };
    write_client_message(&mut writer, &channel, &start).await?;

    let reader_crypto = channel.clone();
    let reader_events = events.clone();
    let reader_cancel = cancel.clone();
    let read_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = reader_cancel.cancelled() => break,
                result = crypto::read_record(&mut reader, &reader_crypto) => {
                    match result {
                        Ok((kind, data)) => {
                            if kind == KIND_FRAME {
                                let _ = reader_events.send(ViewerEvent::Frame(data));
                            } else if kind == KIND_JSON {
                                let msg = match serde_json::from_slice::<ServerMsg>(&data) {
                                    Ok(msg) => msg,
                                    Err(_) => continue,
                                };
                                match msg {
                                    ServerMsg::Stats { fps, kbps, width, height, input_enabled, .. } => {
                                        let _ = reader_events.send(ViewerEvent::Stats {
                                            fps, kbps, width, height, input_enabled,
                                        });
                                    }
                                    ServerMsg::InputState { enabled } => {
                                        let _ = reader_events.send(ViewerEvent::InputState(enabled));
                                    }
                                    ServerMsg::Displays { displays, selected } => {
                                        let _ = reader_events.send(ViewerEvent::Displays(displays, selected));
                                    }
                                    ServerMsg::Info { message } => {
                                        let _ = reader_events.send(ViewerEvent::Info(message));
                                    }
                                    ServerMsg::Error { message } => {
                                        let _ = reader_events.send(ViewerEvent::Error(message));
                                    }
                                    ServerMsg::Bye { reason } => {
                                        let _ = reader_events.send(ViewerEvent::Closed(reason));
                                        break;
                                    }
                                    ServerMsg::UpdateResult { ok: false, message }
                                    | ServerMsg::RestartResult { ok: false, message }
                                    | ServerMsg::WindowsUpdateResult { ok: false, message } => {
                                        let _ = reader_events.send(ViewerEvent::Error(message));
                                    }
                                    ServerMsg::UpdateResult { .. }
                                    | ServerMsg::RestartResult { .. }
                                    | ServerMsg::WindowsUpdateResult { .. } => {}
                                    _ => {}
                                }
                            }
                        }
                        Err(crypto::CryptoError::Io(err)) => {
                            let _ = reader_events.send(ViewerEvent::Closed(format!("Connection closed: {err}")));
                            break;
                        }
                        Err(err) => {
                            let _ = reader_events.send(ViewerEvent::Error(format!("Viewer stream failed: {err}")));
                            break;
                        }
                    }
                }
            }
        }
    });

    let writer_crypto = channel.clone();
    let writer_cancel = cancel.clone();
    let writer_events = events.clone();
    let write_task = tokio::spawn(async move {
        let mut ping = interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                _ = writer_cancel.cancelled() => break,
                command = commands.recv() => {
                    let Some(ViewerCommand::Message(msg)) = command else { break };
                    if let Err(err) = write_client_message(&mut writer, &writer_crypto, &msg).await {
                        let _ = writer_events.send(ViewerEvent::Error(format!("Could not send input: {err}")));
                        break;
                    }
                }
                _ = ping.tick() => {
                    let ping = ClientMsg::Ping { stamp: util::now_ms() };
                    if write_client_message(&mut writer, &writer_crypto, &ping).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    tokio::select! {
        _ = cancel.cancelled() => {}
        _ = read_task => {}
        _ = write_task => {}
    }
    Ok(())
}

struct ViewerConnection {
    reader: ReadHalf<BoxedIo>,
    writer: WriteHalf<BoxedIo>,
    channel: ChannelCrypto,
    hello: ViewerHello,
}

/// Resolve and open a normal encrypted host connection, including password or
/// approval authentication and the host greeting. Shared by the live viewer
/// and sessionless commands such as remote update.
async fn open_viewer_connection(
    target: &str,
    password: &str,
    config: &EguiConfig,
    mut on_approval_code: impl FnMut(String),
) -> Result<ViewerConnection, String> {
    let (io, _peer_label) = resolve_and_connect(target, config).await?;
    let (mut reader, mut writer) = tokio::io::split(io);

    let intro = timeout(Duration::from_secs(8), crypto::read_intro(&mut reader))
        .await
        .map_err(|_| "Remote device did not answer in time".to_string())?
        .map_err(|err| format!("Remote device intro failed: {err}"))?;

    let key = if password.is_empty() {
        let keys = timeout(
            Duration::from_secs(12),
            crypto::approval_viewer_finish(&mut reader, &mut writer, &intro),
        )
        .await
        .map_err(|_| "Approval key exchange timed out".to_string())?
        .map_err(|err| format!("Could not establish the approval channel: {err}"))?;
        let channel = ChannelCrypto::new(&keys.key);
        on_approval_code(keys.code.clone());
        let request = ClientMsg::RequestAccess {
            name: util::sanitize_label(&util::hostname(), 64),
            password_proof: None,
        };
        write_client_message(&mut writer, &channel, &request).await?;
        let decision = timeout(
            Duration::from_secs(70),
            read_json_message(&mut reader, &channel),
        )
        .await
        .map_err(|_| "The target did not answer the access request in time".to_string())??;
        match decision {
            ServerMsg::AccessDecision { accepted: true, .. } => {}
            ServerMsg::AccessDecision {
                accepted: false,
                reason,
            } => {
                return Err(if reason.is_empty() {
                    "The target machine declined the connection".to_string()
                } else {
                    reason
                });
            }
            other => {
                return Err(format!(
                    "Remote device sent an unexpected response: {}",
                    server_message_label(&other)
                ));
            }
        }
        keys.key
    } else {
        timeout(
            Duration::from_secs(12),
            crypto::password_viewer_finish(&mut writer, password, &intro),
        )
        .await
        .map_err(|_| "Authentication timed out".to_string())?
        .map_err(|err| format!("Could not authenticate with the remote device: {err}"))?
    };

    let channel = ChannelCrypto::new(&key);
    let hello_msg = timeout(
        Duration::from_secs(8),
        read_json_message(&mut reader, &channel),
    )
    .await
    .map_err(|_| "Remote device did not send a greeting in time".to_string())??;
    let hello = match hello_msg {
        ServerMsg::Hello {
            host_id,
            hostname,
            width,
            height,
            monitor,
            session_id,
            input_enabled,
            host_version,
            shell,
            ..
        } => ViewerHello {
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
            host_version,
            input_enabled,
            shell,
        },
        other => {
            return Err(format!(
                "Remote device sent an unexpected greeting: {}",
                server_message_label(&other)
            ));
        }
    };

    Ok(ViewerConnection {
        reader,
        writer,
        channel,
        hello,
    })
}

/// List hosts currently registered with the relay configured in settings.
pub async fn list_relay_devices(config: &EguiConfig) -> Result<Vec<RelayDevice>, String> {
    let relay_cfg = config
        .relay()
        .ok_or_else(|| "No relay server is configured on this device".to_string())?;
    relay::list_devices(&relay_cfg).await
}

/// Ask a host to update immediately without opening a screen session. The
/// normal handshake authenticates the request, then `RemoteUpdate` is sent
/// instead of `Start`; the host answers with `UpdateResult` and closes.
pub async fn remote_update(
    target: &str,
    password: &str,
    config: &EguiConfig,
    mut on_approval_code: impl FnMut(String),
) -> Result<String, String> {
    let ViewerConnection {
        mut reader,
        mut writer,
        channel,
        ..
    } = open_viewer_connection(target, password, config, &mut on_approval_code).await?;
    write_client_message(&mut writer, &channel, &ClientMsg::RemoteUpdate).await?;
    let reply = timeout(
        Duration::from_secs(20),
        read_json_message(&mut reader, &channel),
    )
    .await
    .map_err(|_| "The host did not answer the update request in time".to_string())?
    .map_err(|err| format!("Could not read the update answer: {err}"))?;
    match reply {
        ServerMsg::UpdateResult { ok: true, message } => Ok(if message.is_empty() {
            "Host update started".to_string()
        } else {
            message
        }),
        ServerMsg::UpdateResult { ok: false, message } => Err(if message.is_empty() {
            "The host refused the update request".to_string()
        } else {
            message
        }),
        other => Err(format!(
            "The host sent an unexpected reply: {}",
            server_message_label(&other)
        )),
    }
}

async fn resolve_and_connect(
    target: &str,
    config: &EguiConfig,
) -> Result<(rdesk_core::io::BoxedIo, String), String> {
    let raw = util::sanitize_target(target)
        .ok_or_else(|| "Enter a valid device ID or address".to_string())?;
    if let Some(rest) = raw.strip_prefix("relay:") {
        let id = util::normalize_id(rest.trim())
            .ok_or_else(|| "A relay target must be a 9-digit device ID".to_string())?;
        let relay_cfg = config
            .relay()
            .ok_or_else(|| "No relay server is configured on this device".to_string())?;
        let stream = timeout(Duration::from_secs(8), relay::connect(&relay_cfg, &id))
            .await
            .map_err(|_| "The relay did not answer in time".to_string())??;
        return Ok((Box::new(stream), format!("relay:{id}")));
    }

    if let Some(id) = util::normalize_id(&raw) {
        let peers = discovery::discover(2200, config.discovery_port, Some(&config.id))
            .await
            .unwrap_or_default();
        if let Some(peer) = peers.into_iter().find(|peer| peer.id == id) {
            let addr = format!("{}:{}", peer.ip, peer.port);
            let stream = timeout(Duration::from_secs(5), TcpStream::connect(&addr))
                .await
                .map_err(|_| "The host did not answer in time".to_string())?
                .map_err(|err| format!("Could not connect to {addr}: {err}"))?;
            let _ = stream.set_nodelay(true);
            return Ok((Box::new(stream), format!("{addr} ({})", peer.hostname)));
        }
        if let Some(relay_cfg) = config.relay() {
            let stream = timeout(Duration::from_secs(8), relay::connect(&relay_cfg, &id))
                .await
                .map_err(|_| "The relay did not answer in time".to_string())??;
            return Ok((Box::new(stream), format!("relay:{id}")));
        }
        return Err(
            "No host with that ID answered on the LAN and no relay is configured".to_string(),
        );
    }

    let addr = if raw.contains(':') {
        raw.clone()
    } else {
        format!("{raw}:{}", config.host_port)
    };
    let stream = timeout(Duration::from_secs(6), TcpStream::connect(&addr))
        .await
        .map_err(|_| "The host did not answer in time".to_string())?
        .map_err(|err| format!("Could not connect to {addr}: {err}"))?;
    let _ = stream.set_nodelay(true);
    Ok((Box::new(stream), addr))
}

async fn write_client_message<W>(
    writer: &mut W,
    channel: &ChannelCrypto,
    message: &ClientMsg,
) -> Result<(), String>
where
    W: AsyncWriteExt + Unpin,
{
    let data =
        serde_json::to_vec(message).map_err(|err| format!("Could not encode command: {err}"))?;
    crypto::write_record(writer, channel, KIND_JSON, &data)
        .await
        .map_err(|err| format!("Could not send command: {err}"))
}

async fn read_json_message<R>(reader: &mut R, channel: &ChannelCrypto) -> Result<ServerMsg, String>
where
    R: AsyncReadExt + Unpin,
{
    loop {
        let (kind, data) = crypto::read_record(reader, channel)
            .await
            .map_err(|err| format!("Could not read host reply: {err}"))?;
        if kind == KIND_JSON {
            return serde_json::from_slice(&data)
                .map_err(|err| format!("Invalid host message: {err}"));
        }
    }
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

pub fn key_mapping(key: egui::Key) -> Option<(String, String)> {
    let name = format!("{key:?}");
    let special = match key {
        egui::Key::ArrowDown => ("ArrowDown", "ArrowDown"),
        egui::Key::ArrowLeft => ("ArrowLeft", "ArrowLeft"),
        egui::Key::ArrowRight => ("ArrowRight", "ArrowRight"),
        egui::Key::ArrowUp => ("ArrowUp", "ArrowUp"),
        egui::Key::Escape => ("Escape", "Escape"),
        egui::Key::Tab => ("Tab", "Tab"),
        egui::Key::Backspace => ("Backspace", "Backspace"),
        egui::Key::Enter => ("Enter", "Enter"),
        egui::Key::Space => ("Space", " "),
        egui::Key::Insert => ("Insert", "Insert"),
        egui::Key::Delete => ("Delete", "Delete"),
        egui::Key::Home => ("Home", "Home"),
        egui::Key::End => ("End", "End"),
        egui::Key::PageUp => ("PageUp", "PageUp"),
        egui::Key::PageDown => ("PageDown", "PageDown"),
        egui::Key::Minus => ("Minus", "-"),
        egui::Key::Period => ("Period", "."),
        egui::Key::Comma => ("Comma", ","),
        egui::Key::Slash => ("Slash", "/"),
        egui::Key::Backslash => ("Backslash", "\\"),
        egui::Key::Semicolon => ("Semicolon", ";"),
        egui::Key::Quote => ("Quote", "'"),
        egui::Key::OpenBracket => ("BracketLeft", "["),
        egui::Key::CloseBracket => ("BracketRight", "]"),
        egui::Key::Equals => ("Equal", "="),
        egui::Key::Backtick => ("Backquote", "`"),
        egui::Key::ShiftLeft | egui::Key::ShiftRight => {
            let side = if key == egui::Key::ShiftLeft {
                "Left"
            } else {
                "Right"
            };
            let code = format!("Shift{side}");
            return Some((code.clone(), "Shift".to_string()));
        }
        egui::Key::ControlLeft | egui::Key::ControlRight => {
            let side = if key == egui::Key::ControlLeft {
                "Left"
            } else {
                "Right"
            };
            let code = format!("Control{side}");
            return Some((code, "Control".to_string()));
        }
        egui::Key::AltLeft | egui::Key::AltRight => {
            let side = if key == egui::Key::AltLeft {
                "Left"
            } else {
                "Right"
            };
            let code = format!("Alt{side}");
            return Some((code, "Alt".to_string()));
        }
        egui::Key::F1 => ("F1", "F1"),
        egui::Key::F2 => ("F2", "F2"),
        egui::Key::F3 => ("F3", "F3"),
        egui::Key::F4 => ("F4", "F4"),
        egui::Key::F5 => ("F5", "F5"),
        egui::Key::F6 => ("F6", "F6"),
        egui::Key::F7 => ("F7", "F7"),
        egui::Key::F8 => ("F8", "F8"),
        egui::Key::F9 => ("F9", "F9"),
        egui::Key::F10 => ("F10", "F10"),
        egui::Key::F11 => ("F11", "F11"),
        egui::Key::F12 => ("F12", "F12"),
        _ => {
            if name.len() == 1 {
                let ch = name.chars().next().unwrap();
                if ch.is_ascii_uppercase() {
                    return Some((format!("Key{ch}"), ch.to_ascii_lowercase().to_string()));
                }
                if ch.is_ascii_digit() {
                    return Some((format!("Digit{ch}"), ch.to_string()));
                }
            }
            return None;
        }
    };
    Some((special.0.to_string(), special.1.to_string()))
}

pub fn modifiers(mods: egui::Modifiers) -> Mods {
    Mods {
        ctrl: mods.ctrl,
        alt: mods.alt,
        shift: mods.shift,
        meta: mods.mac_cmd || mods.command,
    }
}
