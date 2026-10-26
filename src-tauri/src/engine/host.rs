use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;

use tauri::{AppHandle, Emitter, Manager};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{interval_at, timeout, Instant as TokioInstant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::engine::capture::{self, Monitor};
use crate::engine::crypto::{self, ChannelCrypto, KIND_FRAME, KIND_JSON};
use crate::engine::discovery;
use crate::engine::display;
use crate::engine::input::InputState;
use crate::engine::protocol::{CaptureSettings, ClientMsg, Frame, ServerMsg};
use crate::engine::relay::{self, RelayConfig};
use crate::engine::BoxedIo;
use crate::state::{
    emit_host_error, update_host_status, AppState, ConnectionRequestEvent, PendingRequest,
};
use crate::util;

#[derive(Clone)]
pub struct HostConfig {
    pub id: String,
    pub password: Arc<Mutex<String>>,
    pub hostname: String,
    pub port: u16,
    pub discovery_port: u16,
    pub monitor: Monitor,
    pub allow_input: Arc<AtomicBool>,
    pub relay: Option<RelayConfig>,
}

pub fn monitor_label(monitor: &Monitor) -> String {
    let primary = if monitor.primary { " · Primary" } else { "" };
    format!(
        "Display {} — {}×{}{}",
        monitor.index + 1,
        monitor.width,
        monitor.height,
        primary
    )
}

pub async fn run(
    app: AppHandle,
    cfg: HostConfig,
    listener: TcpListener,
    cancel: CancellationToken,
) {
    let active: Arc<Mutex<Option<CancellationToken>>> = Arc::new(Mutex::new(None));

    let discovery_token = cancel.child_token();
    let discovery_cfg = discovery::AnnouncementConfig {
        id: cfg.id.clone(),
        hostname: cfg.hostname.clone(),
        port: cfg.port,
        discovery_port: cfg.discovery_port,
    };
    let discovery_app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = discovery::announce_loop(discovery_cfg, discovery_token).await {
            emit_host_error(&discovery_app, format!("LAN discovery is unavailable: {err}"));
        }
    });

    let (relay_tx, mut relay_rx) = mpsc::channel::<BoxedIo>(4);
    if let Some(relay_cfg) = cfg.relay.clone() {
        let relay_app = app.clone();
        let relay_id = cfg.id.clone();
        let relay_token = cancel.child_token();
        tauri::async_runtime::spawn(async move {
            relay::host_loop(relay_app, relay_cfg, relay_id, relay_tx, relay_token).await;
        });
    } else {
        drop(relay_tx);
    }

    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let (stream, addr) = match accepted {
                    Ok(value) => value,
                    Err(err) => {
                        emit_host_error(&app, format!("Could not accept a viewer: {err}"));
                        continue;
                    }
                };
                let _ = stream.set_nodelay(true);

                let _ = spawn_session(
                    app.clone(),
                    cfg.clone(),
                    Box::new(stream),
                    addr.to_string(),
                    cancel.clone(),
                    active.clone(),
                );
            }
            Some(io) = relay_rx.recv() => {
                if let Err(io) = spawn_session(
                    app.clone(),
                    cfg.clone(),
                    io,
                    "relay".to_string(),
                    cancel.clone(),
                    active.clone(),
                ) {
                    queue_relay_session(app.clone(), cfg.clone(), io, cancel.clone(), active.clone());
                }
            }
        }
    }

    if let Some(token) = active.lock().expect("active session lock poisoned").take() {
        token.cancel();
    }
    update_host_status(&app, |status| {
        status.running = false;
        status.connected = false;
        status.peer = None;
        status.fps = 0.0;
        status.kbps = 0.0;
        status.relay = false;
    });
}

fn spawn_session(
    app: AppHandle,
    cfg: HostConfig,
    io: BoxedIo,
    peer: String,
    cancel: CancellationToken,
    active: Arc<Mutex<Option<CancellationToken>>>,
) -> Result<(), BoxedIo> {
    let session_cancel = cancel.child_token();
    {
        let mut slot = active.lock().expect("active session lock poisoned");
        if slot.is_some() {
            return Err(io);
        }
        *slot = Some(session_cancel.clone());
    }

    let session_app = app.clone();
    let session_cfg = cfg.clone();
    let active_ref = active.clone();
    let log_peer = peer.clone();
    tokio::spawn(async move {
        let result = session(
            session_app.clone(),
            session_cfg.clone(),
            io,
            peer,
            session_cancel.clone(),
        )
        .await;
        match &result {
            Ok(()) => crate::state::log_event(
                &session_app,
                format!("host session ended: {log_peer}"),
            ),
            Err(_) => {}
        }
        if let Err(err) = result {
            if !session_cancel.is_cancelled() {
                emit_host_error(&session_app, err);
            }
        }
        *active_ref.lock().expect("active session lock poisoned") = None;
        update_host_status(&session_app, |status| {
            status.connected = false;
            status.peer = None;
            status.fps = 0.0;
            status.kbps = 0.0;
            status.allow_input = session_cfg.allow_input.load(Ordering::Relaxed);
        });
    });

    Ok(())
}

/// A relayed viewer can arrive while the previous session is still tearing down.
/// Hold its stream briefly instead of failing the connection.
fn queue_relay_session(
    app: AppHandle,
    cfg: HostConfig,
    io: BoxedIo,
    cancel: CancellationToken,
    active: Arc<Mutex<Option<CancellationToken>>>,
) {
    tokio::spawn(async move {
        let mut pending = Some(io);
        for _ in 0..40 {
            if cancel.is_cancelled() {
                return;
            }
            let stream = match pending.take() {
                Some(stream) => stream,
                None => return,
            };
            match spawn_session(
                app.clone(),
                cfg.clone(),
                stream,
                "relay".to_string(),
                cancel.clone(),
                active.clone(),
            ) {
                Ok(()) => return,
                Err(stream) => pending = Some(stream),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

enum ViewerInput {
    Message(ClientMsg),
    Closed,
    Failed(String),
}

async fn session(
    app: AppHandle,
    cfg: HostConfig,
    io: BoxedIo,
    peer: String,
    cancel: CancellationToken,
) -> Result<(), String> {
    let (mut reader, mut writer) = tokio::io::split(io);

    let host_intro = match timeout(Duration::from_secs(5), crypto::write_intro(&mut writer)).await
    {
        Ok(Ok(intro)) => intro,
        Ok(Err(_)) | Err(_) => return Ok(()),
    };

    let mode = match timeout(Duration::from_secs(10), crypto::read_mode(&mut reader)).await {
        Ok(Ok(mode)) => mode,
        Ok(Err(crypto::CryptoError::Io(_))) | Err(_) => return Ok(()),
        Ok(Err(err)) => return Err(format!("Viewer handshake failed: {err}")),
    };
    crate::state::log_event(&app, format!("host session from {peer}: mode {mode}"));

    let intro = host_intro.intro;
    let mut approval_code = None;
    let key = match mode {
        crypto::MODE_PASSWORD => {
            let password = cfg
                .password
                .lock()
                .expect("host password lock poisoned")
                .clone();
            match timeout(
                Duration::from_secs(12),
                crypto::password_host_finish(&mut reader, &password, &host_intro.intro),
            )
            .await
            {
                Ok(Ok(key)) => key,
                Ok(Err(crypto::CryptoError::Authentication)) => {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    return Err(format!("A viewer at {peer} failed password authentication"));
                }
                Ok(Err(crypto::CryptoError::Io(_))) | Err(_) => return Ok(()),
                Ok(Err(err)) => return Err(format!("Viewer handshake failed: {err}")),
            }
        }
        crypto::MODE_APPROVAL => {
            let keys = match timeout(
                Duration::from_secs(12),
                crypto::approval_host_finish(&mut reader, &mut writer, host_intro),
            )
            .await
            {
                Ok(Ok(keys)) => keys,
                Ok(Err(crypto::CryptoError::Authentication)) => {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    return Err(format!("A viewer at {peer} failed key confirmation"));
                }
                Ok(Err(crypto::CryptoError::Io(_))) | Err(_) => return Ok(()),
                Ok(Err(err)) => return Err(format!("Viewer handshake failed: {err}")),
            };
            approval_code = Some(keys.code);
            keys.key
        }
        _ => unreachable!("read_mode validates mode"),
    };
    let channel = ChannelCrypto::new(&key);
    let session_id = util::random_hex(8);

    // `read_record` is not cancellation safe. A prompt, stats tick, or
    // cancellation must not interrupt a partially read viewer record, so read
    // in a dedicated task and feed complete messages into the session.
    let (input_tx, mut input_rx) = mpsc::channel::<ViewerInput>(32);
    let reader_crypto = channel.clone();
    let reader_task = tokio::spawn(async move {
        loop {
            match crypto::read_record(&mut reader, &reader_crypto).await {
                Ok((KIND_JSON, data)) => {
                    let message = match serde_json::from_slice::<ClientMsg>(&data) {
                        Ok(message) => ViewerInput::Message(message),
                        Err(err) => {
                            ViewerInput::Failed(format!("Viewer sent an invalid command: {err}"))
                        }
                    };
                    let failed = matches!(&message, ViewerInput::Failed(_));
                    if input_tx.send(message).await.is_err() || failed {
                        break;
                    }
                }
                Ok((KIND_FRAME, _)) | Ok((_, _)) => {}
                Err(crypto::CryptoError::Io(_)) => {
                    let _ = input_tx.send(ViewerInput::Closed).await;
                    break;
                }
                Err(err) => {
                    let _ = input_tx
                        .send(ViewerInput::Failed(format!(
                            "Viewer connection ended: {err}"
                        )))
                        .await;
                    break;
                }
            }
        }
    });

    if let Some(code) = approval_code {
        let (viewer_name, password_ok) = match timeout(
            Duration::from_secs(10),
            input_rx.recv(),
        )
        .await
        {
            Ok(Some(ViewerInput::Message(ClientMsg::RequestAccess {
                name,
                password_proof,
            }))) => {
                let viewer_name = util::sanitize_label(&name, 64);
                let password_ok = password_proof
                    .as_deref()
                    .and_then(|encoded| BASE64.decode(encoded).ok())
                    .map(|proof| {
                        let password = cfg
                            .password
                            .lock()
                            .expect("host password lock poisoned")
                            .clone();
                        crypto::verify_password_proof(&password, &intro, &proof)
                    })
                    .unwrap_or(false);
                (viewer_name, password_ok)
            }
            Ok(Some(ViewerInput::Message(_))) => {
                return Err("Viewer sent an unexpected approval request".to_string())
            }
            Ok(Some(ViewerInput::Closed)) | Ok(None) => {
                return Err("Viewer disconnected before requesting access".to_string())
            }
            Ok(Some(ViewerInput::Failed(err))) => return Err(err),
            Err(_) => return Err("Viewer did not request access in time".to_string()),
        };

        let accepted = if password_ok {
            // A correct password authorizes the session immediately.
            crate::state::log_event(&app, format!("host password accepted for {peer}"));
            true
        } else {
            // No password (or a wrong one): the host decides.
            let request_id = util::random_hex(8);
            let (decision_tx, mut decision_rx) = oneshot::channel();
            {
                let state = app.state::<AppState>();
                let mut slot = state
                    .pending_request
                    .lock()
                    .expect("pending request lock poisoned");
                if slot.is_some() {
                    return Err("Another access request is already pending".to_string());
                }
                *slot = Some(PendingRequest {
                    id: request_id.clone(),
                    sender: decision_tx,
                });
            }

            let _ = app.emit(
                "connection-request",
                ConnectionRequestEvent {
                    request_id: request_id.clone(),
                    peer: peer.clone(),
                    name: viewer_name.clone(),
                    code,
                },
            );

            let accepted = tokio::select! {
                biased;
                _ = cancel.cancelled() => false,
                result = &mut decision_rx => matches!(result, Ok(true)),
                result = timeout(Duration::from_secs(60), async {
                    loop {
                        match input_rx.recv().await {
                            Some(ViewerInput::Message(ClientMsg::PasswordProof { proof })) => {
                                if let Ok(proof) = BASE64.decode(proof) {
                                    let password = cfg
                                        .password
                                        .lock()
                                        .expect("host password lock poisoned")
                                        .clone();
                                    if crypto::verify_password_proof(&password, &intro, &proof) {
                                        break true;
                                    }
                                }
                            }
                            Some(ViewerInput::Message(_)) => {}
                            Some(ViewerInput::Closed) | None => break false,
                            Some(ViewerInput::Failed(_)) => break false,
                        }
                    }
                }) => result.unwrap_or(false),
            };

            {
                let state = app.state::<AppState>();
                let mut slot = state
                    .pending_request
                    .lock()
                    .expect("pending request lock poisoned");
                if slot.as_ref().is_some_and(|request| request.id == request_id) {
                    slot.take();
                }
            }
            let _ = app.emit("connection-request-closed", request_id.clone());
            accepted
        };

        let decision = ServerMsg::AccessDecision {
            accepted,
            reason: if accepted {
                String::new()
            } else {
                "The target machine declined the connection".to_string()
            },
        };
        let data = serde_json::to_vec(&decision)
            .map_err(|e| format!("Could not encode the access decision: {e}"))?;
        crate::state::log_event(
            &app,
            format!(
                "host access {} for {peer}",
                if accepted { "accepted" } else { "declined" }
            ),
        );
        let _ = timeout(
            Duration::from_secs(5),
            crypto::write_record(&mut writer, &channel, KIND_JSON, &data),
        )
        .await;
        if !accepted {
            return Ok(());
        }
    }

    let hello = ServerMsg::Hello {
        host_id: cfg.id.clone(),
        hostname: cfg.hostname.clone(),
        width: cfg.monitor.width,
        height: cfg.monitor.height,
        monitor: monitor_label(&cfg.monitor),
        session_id: session_id.clone(),
        input_enabled: cfg.allow_input.load(Ordering::Relaxed),
        fit_display: true,
    };
    let hello_json =
        serde_json::to_vec(&hello).map_err(|e| format!("Could not encode the host hello: {e}"))?;
    timeout(
        Duration::from_secs(8),
        crypto::write_record(&mut writer, &channel, KIND_JSON, &hello_json),
    )
    .await
    .map_err(|_| "Viewer did not accept the host hello in time".to_string())?
    .map_err(|e| format!("Could not send the host hello: {e}"))?;

    let start = match timeout(Duration::from_secs(12), input_rx.recv()).await {
        Ok(Some(ViewerInput::Message(ClientMsg::Start {
            fps,
            quality,
            max_width,
            name,
        }))) => (CaptureSettings::clamped(fps, quality, max_width), name),
        Ok(Some(ViewerInput::Message(_))) => {
            return Err("Viewer sent an unexpected first message".to_string())
        }
        Ok(Some(ViewerInput::Closed)) | Ok(None) => {
            return Err("Viewer handshake ended early".to_string())
        }
        Ok(Some(ViewerInput::Failed(err))) => return Err(err),
        Err(_) => return Err("Viewer did not request a screen stream in time".to_string()),
    };

    crate::state::log_event(
        &app,
        format!(
            "host stream requested by {peer}: {} fps, quality {}, max width {}",
            start.0.fps, start.0.quality, start.0.max_width
        ),
    );

    let settings = start.0;
    let viewer_name = util::sanitize_label(&start.1, 64);
    let peer_label = if viewer_name == "Unknown" || viewer_name.is_empty() {
        peer.clone()
    } else {
        format!("{viewer_name} · {peer}")
    };
    let monitor_text = monitor_label(&cfg.monitor);

    update_host_status(&app, |status| {
        status.running = true;
        status.connected = true;
        status.peer = Some(peer_label.clone());
        status.monitor = monitor_text.clone();
        status.width = 0;
        status.height = 0;
        status.fps = 0.0;
        status.kbps = 0.0;
        status.allow_input = cfg.allow_input.load(Ordering::Relaxed);
    });

    let live = Arc::new(capture::LiveSettings::new(settings));
    let (frame_tx, frame_rx) = mpsc::channel::<Frame>(4);
    let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel::<ServerMsg>();
    let (capture_error_tx, mut capture_error_rx) = mpsc::unbounded_channel::<String>();
    let frames_sent = Arc::new(AtomicU64::new(0));
    let bytes_sent = Arc::new(AtomicU64::new(0));
    let frame_width = Arc::new(AtomicU32::new(0));
    let frame_height = Arc::new(AtomicU32::new(0));

    let mut capture_session = match capture::CaptureSession::start(&cfg.monitor, live.clone()) {
        Ok(session) => {
            if let Some(note) = session.startup_note() {
                crate::state::log_event(&app, format!("host capture fallback: {note}"));
            }
            crate::state::log_event(
                &app,
                format!("host capture started ({})", session.backend_name()),
            );
            session
        }
        Err(err) => {
            let message = format!("Could not start screen capture: {err}");
            if let Ok(data) = serde_json::to_vec(&ServerMsg::Error {
                message: message.clone(),
            }) {
                let _ = timeout(
                    Duration::from_secs(2),
                    crypto::write_record(&mut writer, &channel, KIND_JSON, &data),
                )
                .await;
            }
            return Err(message);
        }
    };
    let capture_error_handle = capture_session.error_handle();
    let capture_frames = capture_session
        .take_frames()
        .ok_or_else(|| "Could not open the screen capture stream".to_string())?;
    let capture_forward_tx = frame_tx.clone();
    let capture_forward_error_tx = capture_error_tx.clone();
    let capture_forward = std::thread::Builder::new()
        .name("rdesk-capture-forward".to_string())
        .spawn(move || loop {
            match capture_frames.recv_timeout(Duration::from_millis(400)) {
                Ok(frame) => {
                    let _ = capture_forward_tx.try_send(frame);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let message = capture_error_handle
                        .lock()
                        .ok()
                        .and_then(|slot| slot.clone());
                    if let Some(message) = message {
                        let _ = capture_forward_error_tx.send(message);
                        return;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    let message = capture_error_handle
                        .lock()
                        .ok()
                        .and_then(|slot| slot.clone())
                        .unwrap_or_else(|| {
                            "Windows Graphics Capture stopped unexpectedly".to_string()
                        });
                    let _ = capture_forward_error_tx.send(message);
                    return;
                }
            }
        })
        .map_err(|e| format!("Could not start the capture forwarder: {e}"))?;

    let writer_crypto = channel.clone();
    let writer_cancel = cancel.clone();
    let writer_frames = frames_sent.clone();
    let writer_bytes = bytes_sent.clone();
    let writer_width = frame_width.clone();
    let writer_height = frame_height.clone();
    let writer_task = tokio::spawn(async move {
        let mut ctrl_rx = ctrl_rx;
        let mut frame_rx = frame_rx;
        loop {
            tokio::select! {
                biased;
                Some(msg) = ctrl_rx.recv() => {
                    let Ok(data) = serde_json::to_vec(&msg) else { break };
                    if crypto::write_record(&mut writer, &writer_crypto, KIND_JSON, &data).await.is_err() {
                        break;
                    }
                }
                Some(frame) = frame_rx.recv() => {
                    if crypto::write_record(&mut writer, &writer_crypto, KIND_FRAME, &frame.jpeg).await.is_err() {
                        break;
                    }
                    writer_frames.fetch_add(1, Ordering::Relaxed);
                    writer_bytes.fetch_add(frame.jpeg.len() as u64, Ordering::Relaxed);
                    writer_width.store(frame.width, Ordering::Relaxed);
                    writer_height.store(frame.height, Ordering::Relaxed);
                }
                else => break,
            }
        }
        writer_cancel.cancel();
    });

    let mut input_state = InputState::new(cfg.monitor.clone());
    // The viewer can ask for a display mode that fits its window. Applying it
    // blocks for a moment, so it runs on the blocking pool while the stream
    // keeps flowing.
    let display_control = Arc::new(Mutex::new(display::DisplayControl::new(&cfg.monitor.name)));
    let (display_tx, mut display_rx) = mpsc::channel::<Result<display::DisplaySize, String>>(2);
    let mut display_busy = false;
    let mut pending_fit: Option<display::DisplaySize> = None;
    let mut last_allowed = cfg.allow_input.load(Ordering::Relaxed);
    let mut timer = interval_at(
        TokioInstant::now() + Duration::from_secs(1),
        Duration::from_secs(1),
    );
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let result: Result<(), String> = loop {
        // Start the next display change once the previous one has finished.
        // Resizes that arrive meanwhile collapse into the latest request.
        if !display_busy {
            if let Some(desired) = pending_fit.take() {
                display_busy = true;
                let control = display_control.clone();
                let results = display_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let outcome = match control.lock() {
                        Ok(mut control) => control.fit(desired),
                        Err(_) => Err("The display controller is unavailable".to_string()),
                    };
                    let _ = results.blocking_send(outcome);
                });
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => break Ok(()),
            error = capture_error_rx.recv() => {
                let message = error.unwrap_or_else(|| "Screen capture stopped unexpectedly".to_string());
                let _ = ctrl_tx.send(ServerMsg::Error { message: format!("Screen capture stopped: {message}") });
                break Err(format!("Screen capture stopped: {message}"));
            }
            _ = timer.tick() => {
                let frames = frames_sent.swap(0, Ordering::Relaxed);
                let bytes = bytes_sent.swap(0, Ordering::Relaxed);
                let width = frame_width.load(Ordering::Relaxed);
                let height = frame_height.load(Ordering::Relaxed);
                let allowed = cfg.allow_input.load(Ordering::Relaxed);
                if allowed != last_allowed {
                    if !allowed {
                        input_state.release_all();
                    }
                    last_allowed = allowed;
                    let _ = ctrl_tx.send(ServerMsg::InputState { enabled: allowed });
                }
                let stats = ServerMsg::Stats {
                    fps: frames as f32,
                    kbps: (bytes.saturating_mul(8) / 1000) as f32,
                    width,
                    height,
                    input_enabled: allowed,
                };
                let _ = ctrl_tx.send(stats);
                update_host_status(&app, |status| {
                    status.fps = frames as f32;
                    status.kbps = (bytes.saturating_mul(8) / 1000) as f32;
                    status.width = width;
                    status.height = height;
                    status.allow_input = allowed;
                });
            }
            display = display_rx.recv() => {
                display_busy = false;
                match display {
                    Some(Ok(size)) => {
                        // The monitor rect (and its origin) move with the mode,
                        // so pointer mapping needs the fresh geometry.
                        if let Some(monitor) = capture::monitor_by_name(&cfg.monitor.name) {
                            input_state.set_monitor(monitor);
                        }
                        crate::state::log_event(
                            &app,
                            format!(
                                "viewer set the shared display to {}x{}",
                                size.width, size.height
                            ),
                        );
                    }
                    Some(Err(err)) => {
                        crate::state::log_event(
                            &app,
                            format!("could not resize the shared display: {err}"),
                        );
                    }
                    None => {}
                }
            }
            input = input_rx.recv() => {
                match input {
                    Some(ViewerInput::Message(ClientMsg::FitDisplay { width, height })) => {
                        pending_fit = Some(display::DisplaySize { width, height });
                    }
                    Some(ViewerInput::Message(ClientMsg::Unknown)) => {}
                    Some(ViewerInput::Message(ClientMsg::Start { fps, quality, max_width, name })) => {
                        live.set(CaptureSettings::clamped(fps, quality, max_width));
                        if !name.trim().is_empty() {
                            update_host_status(&app, |status| {
                                status.peer = Some(format!("{} · {peer}", util::sanitize_label(&name, 64)));
                            });
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::Ping { stamp })) => {
                        let _ = ctrl_tx.send(ServerMsg::Pong { t: stamp });
                    }
                    Some(ViewerInput::Message(ClientMsg::Bye)) => break Ok(()),
                    Some(ViewerInput::Message(ClientMsg::RequestAccess { .. })) => {}
                    Some(ViewerInput::Message(message @ (ClientMsg::Pointer { .. } | ClientMsg::Button { .. } | ClientMsg::Wheel { .. } | ClientMsg::Key { .. }))) => {
                        if cfg.allow_input.load(Ordering::Relaxed) {
                            if let Err(err) = input_state.apply(&message) {
                                eprintln!("input injection warning: {err}");
                            }
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::PasswordProof { .. })) => {}
                    Some(ViewerInput::Closed) | None => break Ok(()),
                    Some(ViewerInput::Failed(message)) => break Err(message),
                }
            }
        }
    };

    reader_task.abort();
    capture_session.stop();
    let _ = capture_forward.join();
    match display_control.lock() {
        Ok(mut control) => control.close(),
        Err(poisoned) => poisoned.into_inner().close(),
    }
    input_state.release_all();
    let _ = ctrl_tx.send(ServerMsg::Bye {
        reason: "The remote session ended".to_string(),
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    writer_task.abort();

    update_host_status(&app, |status| {
        status.connected = false;
        status.peer = None;
        status.fps = 0.0;
        status.kbps = 0.0;
        status.allow_input = cfg.allow_input.load(Ordering::Relaxed);
    });

    result
}


