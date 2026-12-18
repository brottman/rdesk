use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;
use tokio::sync::{mpsc, oneshot, Notify};

use rdesk_core::ipc::{ServiceStatus, UiConfig, UiEvent, UiRequest, UI_PIPE};

use crate::state::{ConnectionRequestEvent, HostStatus};

/// Client for the rDesk Windows service UI pipe. When the service is installed,
/// the app displays its host status/config and forwards approval decisions
/// instead of running the in-process host.
pub struct ServiceClient {
    tx: mpsc::UnboundedSender<UiRequest>,
    status: Arc<Mutex<Option<ServiceStatus>>>,
    config: Arc<Mutex<Option<UiConfig>>>,
    connected: Arc<AtomicBool>,
    ready: Arc<Notify>,
    request_seq: AtomicU64,
    pending_passwords:
        Mutex<HashMap<String, oneshot::Sender<Result<UiConfig, String>>>>,
    pending_master_passwords:
        Mutex<HashMap<String, oneshot::Sender<Result<UiConfig, String>>>>,
    pending_config:
        Mutex<HashMap<String, oneshot::Sender<Result<(UiConfig, bool), String>>>>,
    pending_restart: Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>,
    pending_updates: Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>,
}

impl ServiceClient {
    pub fn start(app: AppHandle) -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let client = Arc::new(Self {
            tx,
            status: Arc::new(Mutex::new(None)),
            config: Arc::new(Mutex::new(None)),
            connected: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(Notify::new()),
            request_seq: AtomicU64::new(0),
            pending_passwords: Mutex::new(HashMap::new()),
            pending_master_passwords: Mutex::new(HashMap::new()),
            pending_config: Mutex::new(HashMap::new()),
            pending_restart: Mutex::new(HashMap::new()),
            pending_updates: Mutex::new(HashMap::new()),
        });
        let task_client = client.clone();
        tauri::async_runtime::spawn(async move {
            run(app, task_client, rx).await;
        });
        client
    }

    pub fn connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> Option<ServiceStatus> {
        self.status.lock().ok().and_then(|slot| slot.clone())
    }

    pub fn config(&self) -> Option<UiConfig> {
        self.config.lock().ok().and_then(|slot| slot.clone())
    }

    /// Waits until the service status and host config are available. Returns
    /// immediately when no service is running, so the portable host can boot
    /// without a delay.
    pub async fn wait_ready(&self, timeout: Duration) {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.status().is_some() && self.config().is_some() {
                return;
            }
            if !self.connected() && !service_running() {
                return;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return;
            }
            // Register before the final check so a reply that lands in between
            // is not missed.
            let notified = self.ready.notified();
            if self.status().is_some() && self.config().is_some() {
                return;
            }
            let _ = tokio::time::timeout(remaining, notified).await;
        }
    }

    pub fn respond_approval(&self, request_id: &str, accepted: bool) {
        let _ = self.tx.send(UiRequest::RespondApproval {
            request_id: request_id.to_string(),
            accepted,
        });
    }

    /// Changes the host password held by the service. The request is
    /// acknowledged with the updated config (or the validation error).
    pub async fn set_password(&self, password: String) -> Result<UiConfig, String> {
        if !self.connected() {
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        let request_id = format!(
            "{}-{}",
            std::process::id(),
            self.request_seq.fetch_add(1, Ordering::Relaxed)
        );
        let (sender, receiver) = oneshot::channel();
        self.pending_passwords
            .lock()
            .map_err(|_| "The service request state is unavailable.".to_string())?
            .insert(request_id.clone(), sender);

        if self
            .tx
            .send(UiRequest::SetPassword {
                request_id: request_id.clone(),
                password,
            })
            .is_err()
        {
            if let Ok(mut pending) = self.pending_passwords.lock() {
                pending.remove(&request_id);
            }
            return Err("The rDesk Windows service is not connected.".to_string());
        }

        match tokio::time::timeout(Duration::from_secs(5), receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("The service closed the password request.".to_string()),
            Err(_) => {
                if let Ok(mut pending) = self.pending_passwords.lock() {
                    pending.remove(&request_id);
                }
                Err("Timed out waiting for the service to change the password.".to_string())
            }
        }
    }

    /// Changes the hidden system master password held by the service. The
    /// user-facing host password is untouched.
    pub async fn set_master_password(&self, password: String) -> Result<UiConfig, String> {
        if !self.connected() {
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        let request_id = format!(
            "{}-{}",
            std::process::id(),
            self.request_seq.fetch_add(1, Ordering::Relaxed)
        );
        let (sender, receiver) = oneshot::channel();
        self.pending_master_passwords
            .lock()
            .map_err(|_| "The service request state is unavailable.".to_string())?
            .insert(request_id.clone(), sender);

        if self
            .tx
            .send(UiRequest::SetMasterPassword {
                request_id: request_id.clone(),
                password,
            })
            .is_err()
        {
            if let Ok(mut pending) = self.pending_master_passwords.lock() {
                pending.remove(&request_id);
            }
            return Err("The rDesk Windows service is not connected.".to_string());
        }

        match tokio::time::timeout(Duration::from_secs(5), receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("The service closed the master password request.".to_string()),
            Err(_) => {
                if let Ok(mut pending) = self.pending_master_passwords.lock() {
                    pending.remove(&request_id);
                }
                Err("Timed out waiting for the service to change the master password.".to_string())
            }
        }
    }

    /// Saves the full host configuration in the service. Returns the accepted
    /// config and whether a service restart is required to apply it.
    pub async fn set_config(&self, config: UiConfig) -> Result<(UiConfig, bool), String> {
        if !self.connected() {
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        let request_id = format!(
            "{}-{}",
            std::process::id(),
            self.request_seq.fetch_add(1, Ordering::Relaxed)
        );
        let (sender, receiver) = oneshot::channel();
        self.pending_config
            .lock()
            .map_err(|_| "The service request state is unavailable.".to_string())?
            .insert(request_id.clone(), sender);
        if self
            .tx
            .send(UiRequest::SetConfig {
                request_id: request_id.clone(),
                config,
            })
            .is_err()
        {
            if let Ok(mut pending) = self.pending_config.lock() {
                pending.remove(&request_id);
            }
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        match tokio::time::timeout(Duration::from_secs(8), receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("The service closed the settings request.".to_string()),
            Err(_) => {
                if let Ok(mut pending) = self.pending_config.lock() {
                    pending.remove(&request_id);
                }
                Err("Timed out waiting for the service to save settings.".to_string())
            }
        }
    }

    /// Asks the service to restart itself. The service acknowledges, then the
    /// pipe closes while a detached helper stops/starts the service.
    pub async fn restart(&self) -> Result<(), String> {
        if !self.connected() {
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        let request_id = format!(
            "{}-{}",
            std::process::id(),
            self.request_seq.fetch_add(1, Ordering::Relaxed)
        );
        let (sender, receiver) = oneshot::channel();
        self.pending_restart
            .lock()
            .map_err(|_| "The service request state is unavailable.".to_string())?
            .insert(request_id.clone(), sender);
        if self
            .tx
            .send(UiRequest::RestartService {
                request_id: request_id.clone(),
            })
            .is_err()
        {
            if let Ok(mut pending) = self.pending_restart.lock() {
                pending.remove(&request_id);
            }
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        match tokio::time::timeout(Duration::from_secs(10), receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("The service closed the restart request.".to_string()),
            Err(_) => {
                if let Ok(mut pending) = self.pending_restart.lock() {
                    pending.remove(&request_id);
                }
                Err("Timed out waiting for the service to restart.".to_string())
            }
        }
    }

    /// Ask the service to download the newest release and apply it as
    /// SYSTEM. Resolves once the service has started the update; the
    /// installer then replaces the UI and service processes.
    pub async fn install_update_now(&self) -> Result<(), String> {
        if !self.connected() {
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        let request_id = format!(
            "{}-{}",
            std::process::id(),
            self.request_seq.fetch_add(1, Ordering::Relaxed)
        );
        let (sender, receiver) = oneshot::channel();
        self.pending_updates
            .lock()
            .map_err(|_| "The service request state is unavailable.".to_string())?
            .insert(request_id.clone(), sender);
        if self
            .tx
            .send(UiRequest::InstallUpdate {
                request_id: request_id.clone(),
            })
            .is_err()
        {
            if let Ok(mut pending) = self.pending_updates.lock() {
                pending.remove(&request_id);
            }
            return Err("The rDesk Windows service is not connected.".to_string());
        }
        match tokio::time::timeout(Duration::from_secs(10), receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("The service closed the update request.".to_string()),
            Err(_) => {
                if let Ok(mut pending) = self.pending_updates.lock() {
                    pending.remove(&request_id);
                }
                Err("Timed out waiting for the service to start the update.".to_string())
            }
        }
    }
}

async fn run(
    app: AppHandle,
    client: Arc<ServiceClient>,
    mut rx: mpsc::UnboundedReceiver<UiRequest>,
) {
    let mut had_connection = false;
    loop {
        let Some(pipe) = connect(had_connection).await else {
            // No service installed or it was stopped; let boot proceed in
            // portable mode.
            client.ready.notify_waiters();
            return;
        };
        had_connection = true;

        client.connected.store(true, Ordering::Relaxed);
        client.ready.notify_waiters();
        let _ = app.emit("service-ready", ());

        let (read, mut write) = tokio::io::split(pipe);
        let mut lines = BufReader::new(read).lines();

        if write_json(&mut write, &UiRequest::Status).await.is_err()
            || write_json(&mut write, &UiRequest::GetConfig).await.is_err()
        {
            client.connected.store(false, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(400)).await;
            continue;
        }

        loop {
            tokio::select! {
                line = lines.next_line() => {
                    match line {
                        Ok(Some(line)) => {
                            if let Ok(event) = serde_json::from_str::<UiEvent>(&line) {
                                handle_event(&app, &client, event);
                            }
                        }
                        _ => break,
                    }
                }
                request = rx.recv() => {
                    let Some(request) = request else { return };
                    if write_json(&mut write, &request).await.is_err() {
                        break;
                    }
                }
            }
        }

        client.connected.store(false, Ordering::Relaxed);
        if let Ok(mut pending) = client.pending_passwords.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(
                    "The rDesk Windows service disconnected.".to_string()
                ));
            }
        }
        if let Ok(mut pending) = client.pending_master_passwords.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(
                    "The rDesk Windows service disconnected.".to_string()
                ));
            }
        }
        if let Ok(mut pending) = client.pending_config.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(
                    "The rDesk Windows service disconnected.".to_string()
                ));
            }
        }
        if let Ok(mut pending) = client.pending_restart.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(
                    "The rDesk Windows service disconnected.".to_string()
                ));
            }
        }
        if let Ok(mut pending) = client.pending_updates.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(
                    "The rDesk Windows service disconnected.".to_string()
                ));
            }
        }
        let _ = app.emit(
            "host-error",
            "The rDesk Windows service disconnected. Reconnecting…".to_string(),
        );
    }
}

/// Opens the UI pipe. The first attempt gives up quickly when no service is
/// running, so portable mode boots fast. After a disconnect we keep trying for
/// 30 seconds because a service restart or an update needs a moment.
async fn connect(after_disconnect: bool) -> Option<tokio::net::windows::named_pipe::NamedPipeClient> {
    let mut failures = 0u32;
    let deadline = after_disconnect
        .then(|| tokio::time::Instant::now() + Duration::from_secs(30));
    loop {
        match ClientOptions::new().open(UI_PIPE) {
            Ok(pipe) => return Some(pipe),
            Err(_) if service_running() => {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Err(_) => {
                if let Some(deadline) = deadline {
                    if tokio::time::Instant::now() < deadline {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        continue;
                    }
                    return None;
                }
                failures += 1;
                if failures >= 3 {
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
    }
}

fn handle_event(app: &AppHandle, client: &ServiceClient, event: UiEvent) {
    match event {
        UiEvent::Status { status } => {
            if let Ok(mut slot) = client.status.lock() {
                *slot = Some(status.clone());
            }
            let _ = app.emit("host-status", service_host_status(&status));
            client.ready.notify_waiters();
        }
        UiEvent::Config { config } => {
            if let Ok(mut slot) = client.config.lock() {
                *slot = Some(config);
            }
            client.ready.notify_waiters();
        }
        UiEvent::ConfigSaved {
            request_id,
            config,
            restart_required,
        } => {
            if let Ok(mut slot) = client.config.lock() {
                *slot = Some(config.clone());
            }
            client.ready.notify_waiters();
            if let Ok(mut pending) = client.pending_config.lock() {
                if let Some(sender) = pending.remove(&request_id) {
                    let _ = sender.send(Ok((config, restart_required)));
                }
            }
        }
        UiEvent::UpdateInstallStarted { request_id } => {
            if let Ok(mut pending) = client.pending_updates.lock() {
                if let Some(sender) = pending.remove(&request_id) {
                    let _ = sender.send(Ok(()));
                }
            }
        }
        UiEvent::Restarting { request_id } => {
            if let Ok(mut pending) = client.pending_restart.lock() {
                if let Some(sender) = pending.remove(&request_id) {
                    let _ = sender.send(Ok(()));
                }
            }
        }
        UiEvent::PasswordSet { request_id, config } => {
            if let Ok(mut slot) = client.config.lock() {
                *slot = Some(config.clone());
            }
            client.ready.notify_waiters();
            if let Ok(mut pending) = client.pending_passwords.lock() {
                if let Some(sender) = pending.remove(&request_id) {
                    let _ = sender.send(Ok(config));
                }
            }
        }
        UiEvent::MasterPasswordSet { request_id, config } => {
            if let Ok(mut slot) = client.config.lock() {
                *slot = Some(config.clone());
            }
            client.ready.notify_waiters();
            if let Ok(mut pending) = client.pending_master_passwords.lock() {
                if let Some(sender) = pending.remove(&request_id) {
                    let _ = sender.send(Ok(config));
                }
            }
        }
        UiEvent::RequestError { request_id, message } => {
            let mut resolved = false;
            if let Ok(mut pending) = client.pending_config.lock() {
                if let Some(sender) = pending.remove(&request_id) {
                    let _ = sender.send(Err(message.clone()));
                    resolved = true;
                }
            }
            if !resolved {
                if let Ok(mut pending) = client.pending_passwords.lock() {
                    if let Some(sender) = pending.remove(&request_id) {
                        let _ = sender.send(Err(message.clone()));
                        resolved = true;
                    }
                }
            }
            if !resolved {
                if let Ok(mut pending) = client.pending_master_passwords.lock() {
                    if let Some(sender) = pending.remove(&request_id) {
                        let _ = sender.send(Err(message.clone()));
                        resolved = true;
                    }
                }
            }
            if !resolved {
                if let Ok(mut pending) = client.pending_restart.lock() {
                    if let Some(sender) = pending.remove(&request_id) {
                        let _ = sender.send(Err(message));
                    }
                }
            }
        }
        UiEvent::ApprovalRequest {
            request_id,
            peer,
            name,
            code,
        } => {
            let _ = app.emit(
                "connection-request",
                ConnectionRequestEvent {
                    request_id,
                    peer,
                    name,
                    code,
                },
            );
        }
        UiEvent::ApprovalClosed { request_id } => {
            let _ = app.emit("connection-request-closed", request_id);
        }
        UiEvent::Error { message } => {
            let _ = app.emit("host-error", message);
        }
    }
}

/// Whether the Windows service is running (or starting). The app waits for its
/// pipe only in that case, so a machine without the service still boots
/// straight into portable mode.
#[cfg(windows)]
fn service_running() -> bool {
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
        SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS_PROCESS,
        SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS,
    };

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let name = wide("rDeskHost");
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return false;
        }
        let service = OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS);
        if service.is_null() {
            CloseServiceHandle(manager);
            return false;
        }

        let mut status: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed = 0u32;
        let queried = QueryServiceStatusEx(
            service,
            SC_STATUS_PROCESS_INFO,
            &mut status as *mut SERVICE_STATUS_PROCESS as *mut u8,
            std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        ) != 0;

        CloseServiceHandle(service);
        CloseServiceHandle(manager);
        queried
            && matches!(
                status.dwCurrentState,
                SERVICE_RUNNING | SERVICE_START_PENDING
            )
    }
}

#[cfg(not(windows))]
fn service_running() -> bool {
    false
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

async fn write_json<W: AsyncWrite + Unpin>(
    write: &mut W,
    request: &UiRequest,
) -> Result<(), ()> {
    let mut line = serde_json::to_vec(request).map_err(|_| ())?;
    line.push(b'\n');
    write.write_all(&line).await.map_err(|_| ())?;
    write.flush().await.map_err(|_| ())
}
