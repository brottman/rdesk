use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{broadcast, oneshot};
use tokio_util::sync::CancellationToken;

use rdesk_core::ipc::{ServiceControl, ServiceStatus, UiConfig, UiEvent, UiRequest};
use rdesk_core::relay::RelayConfig;

use crate::{config, log, pipe};

/// Wake signals for the update loop in `main`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateWake {
    /// An explicit request from the UI, tray, or an authenticated viewer.
    Manual,
}

/// Shared state for the UI pipe: status, connected clients, the host config,
/// and pending approval decisions from the agent control pipe.
pub struct UiHub {
    status: RwLock<ServiceStatus>,
    config: RwLock<UiConfig>,
    data_dir: PathBuf,
    active_id: String,
    active_host_port: u16,
    active_discovery_port: u16,
    /// Relay settings the running loop was started with. Updated whenever a
    /// settings save hands new relay settings to the loop manager in `main`,
    /// so relay changes apply without a service restart.
    active_relay: Mutex<Option<RelayConfig>>,
    relay_changes: UnboundedSender<Option<RelayConfig>>,
    update_requests: UnboundedSender<UpdateWake>,
    events: broadcast::Sender<UiEvent>,
    ui_connected: AtomicBool,
    pending: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    agent_controls: Mutex<Vec<UnboundedSender<ServiceControl>>>,
}

impl UiHub {
    pub fn new(
        status: ServiceStatus,
        config: UiConfig,
        data_dir: PathBuf,
        relay_changes: UnboundedSender<Option<RelayConfig>>,
        update_requests: UnboundedSender<UpdateWake>,
    ) -> Arc<Self> {
        let (events, _) = broadcast::channel(64);
        let active_id = config.id.clone();
        let active_host_port = config.host_port;
        let active_discovery_port = config.discovery_port;
        let active_relay =
            RelayConfig::from_settings(&config.relay_url, &config.relay_secret);
        Arc::new(Self {
            status: RwLock::new(status),
            config: RwLock::new(config),
            data_dir,
            active_id,
            active_host_port,
            active_discovery_port,
            active_relay: Mutex::new(active_relay),
            relay_changes,
            update_requests,
            events,
            ui_connected: AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
            agent_controls: Mutex::new(Vec::new()),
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

    /// Persists the hidden system master password separately from the host
    /// password. New sessions accept either password.
    pub fn set_master_password(&self, password: String) -> Result<UiConfig, String> {
        if password.len() < 12 || password.len() > 64 {
            return Err("Master password must be between 12 and 64 characters.".to_string());
        }
        config::set_master_password(&self.data_dir, &password)?;
        let config = {
            let mut guard = self.config.write().expect("ui config lock poisoned");
            guard.master_password = password;
            guard.clone()
        };
        let _ = self.events.send(UiEvent::Config {
            config: config.clone(),
        });
        log::write("system master password updated");
        Ok(config)
    }

    /// Validates and persists the full host configuration from Settings.
    /// Password, display, and input changes are picked up by new sessions.
    /// Relay changes restart the relay loop immediately (see `relay_changes`);
    /// port and ID changes still need a service restart to rebind/re-register.
    pub fn apply_config(&self, mut config: UiConfig) -> Result<(UiConfig, bool), String> {
        config.id = rdesk_core::util::normalize_id(&config.id)
            .ok_or_else(|| "The device ID must be 9 digits and cannot start with 0.".to_string())?;
        if config.password.len() < 6 || config.password.len() > 64 {
            return Err("Password must be between 6 and 64 characters.".to_string());
        }
        if config.host_port < 1024 {
            return Err("Host port must be at least 1024.".to_string());
        }
        if config.discovery_port < 1024 {
            return Err("Discovery port must be at least 1024.".to_string());
        }
        if config.monitor_index > 32 {
            return Err("The selected display is not valid.".to_string());
        }
        // Remote input is always allowed for the primary viewer; view-only is
        // a viewer-side mode, not a host setting.
        config.allow_input = true;
        // The hidden master password is changed only through its dedicated
        // command; ordinary settings saves must preserve it.
        config.master_password = self
            .config
            .read()
            .expect("ui config lock poisoned")
            .master_password
            .clone();
        // Updates are manual only for now; ignore any stale automatic flag
        // sent by an older UI or config.
        config.auto_update = false;
        config.relay_url = if config.relay_url.trim().is_empty() {
            String::new()
        } else {
            rdesk_core::relay::normalize_base(&config.relay_url)?
        };
        if !config.relay_url.is_empty() && config.relay_secret.trim().len() < 16 {
            return Err("The relay secret must be at least 16 characters.".to_string());
        }

        config::save(&self.data_dir, &config)?;

        let next_relay =
            RelayConfig::from_settings(&config.relay_url, &config.relay_secret);
        let relay_changed = {
            let mut active = self.active_relay.lock().expect("active relay lock poisoned");
            let changed = *active != next_relay;
            if changed {
                *active = next_relay.clone();
            }
            changed
        };

        let restart_required = config.id != self.active_id
            || config.host_port != self.active_host_port
            || config.discovery_port != self.active_discovery_port;

        {
            let mut guard = self.config.write().expect("ui config lock poisoned");
            *guard = config.clone();
        }
        if relay_changed {
            // The loop manager in `main` aborts the old registration loop and
            // starts a new one with these settings. A dropped receiver only
            // means the service is shutting down.
            let _ = self.relay_changes.send(next_relay);
        }
        self.update(|status| {
            status.monitor = config.monitor_index;
            status.allow_input = config.allow_input;
        });
        self.broadcast_input_enabled(config.allow_input);
        match self.events.send(UiEvent::Config {
            config: config.clone(),
        }) {
            Ok(_) => {}
            Err(_) => {}
        }
        log::write(format!(
            "host config saved (restart required: {restart_required}, relay changed: {relay_changed})"
        ));
        Ok((config, restart_required))
    }

    /// Track an agent control connection so live input-policy changes can reach it.
    pub fn register_agent_control(&self, sender: UnboundedSender<ServiceControl>) {
        self.agent_controls
            .lock()
            .expect("agent control list lock poisoned")
            .push(sender);
    }

    pub fn unregister_agent_control(&self, sender: &UnboundedSender<ServiceControl>) {
        self.agent_controls
            .lock()
            .expect("agent control list lock poisoned")
            .retain(|existing| !existing.same_channel(sender));
    }

    pub fn broadcast_input_enabled(&self, enabled: bool) {
        self.agent_controls
            .lock()
            .expect("agent control list lock poisoned")
            .retain(|sender| sender.send(ServiceControl::InputEnabled { enabled }).is_ok());
    }

    /// Ask the update loop to download and apply the newest release immediately.
    pub fn request_update_install(&self) {
        let _ = self.update_requests.send(UpdateWake::Manual);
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
            result = handle_client(read, write, hub.clone(), &mut events, status, cancel.clone()) => result,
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
    cancel: CancellationToken,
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
                    Ok(UiRequest::SetConfig {
                        request_id,
                        config,
                    }) => match hub.apply_config(config) {
                        Ok((config, restart_required)) => {
                            write_event(
                                &mut write,
                                &UiEvent::ConfigSaved {
                                    request_id,
                                    config,
                                    restart_required,
                                },
                            )
                            .await?;
                        }
                        Err(message) => {
                            write_event(&mut write, &UiEvent::RequestError { request_id, message })
                                .await?;
                        }
                    },
                    Ok(UiRequest::RestartService { request_id }) => {
                        match crate::restart::spawn() {
                            Ok(()) => {
                                write_event(&mut write, &UiEvent::Restarting { request_id })
                                    .await?;
                                cancel.cancel();
                                return Ok(());
                            }
                            Err(message) => {
                                write_event(
                                    &mut write,
                                    &UiEvent::RequestError { request_id, message },
                                )
                                .await?;
                            }
                        }
                    }
                    Ok(UiRequest::InstallUpdate { request_id }) => {
                        hub.request_update_install();
                        write_event(&mut write, &UiEvent::UpdateInstallStarted { request_id })
                            .await?;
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
                    Ok(UiRequest::SetMasterPassword {
                        request_id,
                        password,
                    }) => match hub.set_master_password(password) {
                        Ok(config) => {
                            write_event(
                                &mut write,
                                &UiEvent::MasterPasswordSet { request_id, config },
                            )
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
