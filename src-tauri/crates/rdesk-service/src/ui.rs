use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, oneshot};
use tokio_util::sync::CancellationToken;

use rdesk_core::ipc::{ServiceStatus, UiConfig, UiEvent, UiRequest};

use crate::{config, log, pipe};

/// Shared state for the UI pipe: status, connected clients, the host config,
/// and pending approval decisions from the agent control pipe.
pub struct UiHub {
    status: RwLock<ServiceStatus>,
    config: RwLock<UiConfig>,
    data_dir: PathBuf,
    events: broadcast::Sender<UiEvent>,
    ui_connected: AtomicBool,
    pending: Mutex<HashMap<String, oneshot::Sender<bool>>>,
}

impl UiHub {
    pub fn new(status: ServiceStatus, config: UiConfig, data_dir: PathBuf) -> Arc<Self> {
        let (events, _) = broadcast::channel(64);
        Arc::new(Self {
            status: RwLock::new(status),
            config: RwLock::new(config),
            data_dir,
            events,
            ui_connected: AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
        })
    }

    pub fn status(&self) -> ServiceStatus {
        self.status
            .read()
            .expect("ui status lock poisoned")
            .clone()
    }

    pub fn config(&self) -> UiConfig {
        self.config
            .read()
            .expect("ui config lock poisoned")
            .clone()
    }

    /// Persists a new host password and publishes the updated config. The
    /// agent reads the password from this config when a session starts, so new
    /// connections use it without restarting the service.
    pub fn set_password(&self, password: String) -> Result<UiConfig, String> {
        if password.len() < 6 || password.len() > 64 {
            return Err("Password must be between 6 and 64 characters.".to_string());
        }
        config::set_password(&self.data_dir, &password)?;
        let config = {
            let mut guard = self.config.write().expect("ui config lock poisoned");
            guard.password = password;
            guard.clone()
        };
        let _ = self.events.send(UiEvent::Config {
            config: config.clone(),
        });
        log::write("host password updated");
        Ok(config)
    }

    pub fn update(&self, update: impl FnOnce(&mut ServiceStatus)) {
        let status = {
            let mut guard = self.status.write().expect("ui status lock poisoned");
            update(&mut guard);
            guard.clone()
        };
        let _ = self.events.send(UiEvent::Status { status });
    }

    pub fn set_ui_connected(&self, connected: bool) {
        self.ui_connected.store(connected, Ordering::Relaxed);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<UiEvent> {
        self.events.subscribe()
    }

    /// Returns a decision receiver, or `None` when no UI is attached (the
    /// caller should deny immediately).
    pub fn request_approval(
        &self,
        request_id: String,
        peer: String,
        name: String,
        code: String,
    ) -> Option<oneshot::Receiver<bool>> {
        if !self.ui_connected.load(Ordering::Relaxed) {
            return None;
        }
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .expect("approval lock poisoned")
            .insert(request_id.clone(), sender);
        let _ = self.events.send(UiEvent::ApprovalRequest {
            request_id,
            peer,
            name,
            code,
        });
        Some(receiver)
    }

    pub fn respond(&self, request_id: &str, accepted: bool) -> bool {
        let sender = self
            .pending
            .lock()
            .expect("approval lock poisoned")
            .remove(request_id);
        if let Some(sender) = sender {
            let _ = sender.send(accepted);
            let _ = self.events.send(UiEvent::ApprovalClosed {
                request_id: request_id.to_string(),
            });
            true
        } else {
            false
        }
    }

    /// Removes a prompt that is no longer relevant: accepted by password,
    /// timed out, or the viewer disconnected. The host has already stopped
    /// waiting, so the decision receiver resolves false.
    pub fn close_approval(&self, request_id: &str) {
        let sender = self
            .pending
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(request_id));
        drop(sender);
        let _ = self.events.send(UiEvent::ApprovalClosed {
            request_id: request_id.to_string(),
        });
    }

    /// Deny everything still waiting, e.g. when the UI disconnects.
    pub fn deny_all(&self) {
        let pending: Vec<(String, oneshot::Sender<bool>)> = self
            .pending
            .lock()
            .expect("approval lock poisoned")
            .drain()
            .collect();
        for (request_id, sender) in pending {
            let _ = sender.send(false);
            let _ = self.events.send(UiEvent::ApprovalClosed { request_id });
        }
    }
}

pub async fn serve(
    pipe_name: &'static str,
    sddl: String,
    hub: Arc<UiHub>,
    cancel: CancellationToken,
) {
    loop {
        if cancel.is_cancelled() {
            break;
        }
        let Some(server) = pipe::accept(
            "ui",
            pipe_name,
            sddl.clone(),
            cancel.clone(),
            Duration::from_secs(60),
        )
        .await
        else {
            continue;
        };

        // The UI pipe is interactive-user accessible. Keep it to the console
        // session so another logged-in or RDP session cannot read the host
        // password or answer approval prompts.
        if let Some(session) = pipe::client_session(&server) {
            let console = unsafe {
                windows_sys::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId()
            };
            if console != u32::MAX && session != console {
                log::write(format!(
                    "ui connection from session {session} rejected (console session {console})"
                ));
                continue;
            }
        }

        log::write("ui connected");
        hub.set_ui_connected(true);
        let status = hub.status();
        let (read, write) = tokio::io::split(server);
        let mut events = hub.subscribe();
        let result = tokio::select! {
            _ = cancel.cancelled() => Ok(()),
            result = handle_client(read, write, hub.clone(), &mut events, status) => result,
        };
        hub.set_ui_connected(false);
        hub.deny_all();
        if let Err(err) = result {
            log::write(format!("ui client ended: {err}"));
        }
        log::write("ui disconnected");
    }
}

async fn handle_client<R, W>(
    read: R,
    mut write: W,
    hub: Arc<UiHub>,
    events: &mut broadcast::Receiver<UiEvent>,
    status: ServiceStatus,
) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    write_event(&mut write, &UiEvent::Status { status }).await?;
    let mut lines = BufReader::new(read).lines();

    loop {
        tokio::select! {
            event = events.recv() => {
                match event {
                    Ok(event) => write_event(&mut write, &event).await?,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                }
            }
            line = lines.next_line() => {
                let line = line
                    .map_err(|err| err.to_string())?
                    .ok_or_else(|| "ui closed the pipe".to_string())?;
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<UiRequest>(&line) {
                    Ok(UiRequest::Status) => {
                        write_event(&mut write, &UiEvent::Status { status: hub.status() }).await?;
                    }
                    Ok(UiRequest::GetConfig) => {
                        write_event(&mut write, &UiEvent::Config { config: hub.config() }).await?;
                    }
                    Ok(UiRequest::SetPassword {
                        request_id,
                        password,
                    }) => match hub.set_password(password) {
                        Ok(config) => {
                            write_event(&mut write, &UiEvent::PasswordSet { request_id, config })
                                .await?;
                        }
                        Err(message) => {
                            write_event(&mut write, &UiEvent::RequestError { request_id, message })
                                .await?;
                        }
                    },
                    Ok(UiRequest::RespondApproval { request_id, accepted }) => {
                        if !hub.respond(&request_id, accepted) {
                            write_event(
                                &mut write,
                                &UiEvent::Error {
                                    message: format!("no pending approval {request_id}"),
                                },
                            )
                            .await?;
                        }
                    }
                    Err(err) => {
                        write_event(
                            &mut write,
                            &UiEvent::Error {
                                message: format!("invalid UI request: {err}"),
                            },
                        )
                        .await?;
                    }
                }
            }
        }
    }
}

async fn write_event<W: AsyncWrite + Unpin>(
    write: &mut W,
    event: &UiEvent,
) -> Result<(), String> {
    let mut line = serde_json::to_vec(event)
        .map_err(|err| format!("could not encode the UI event: {err}"))?;
    line.push(b'\n');
    write
        .write_all(&line)
        .await
        .map_err(|err| format!("could not write the UI event: {err}"))
}
