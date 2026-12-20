//! Client for the rDesk Windows host service UI named pipe.
//!
//! On Windows the installed service exposes `rDeskHost` over `UI_PIPE`. The
//! app connects when the service is running, displays the service's host
//! status/config instead of running its own in-process host, routes approval
//! decisions and password/config changes over the pipe, and can ask the service
//! to restart or install an update. On other platforms this compiles to a stub
//! that always reports "not connected", so the portable host is used.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use tokio::sync::mpsc;

use rdesk_core::ipc::{ServiceStatus, UiConfig};

/// Unsolicited events and request completions delivered to the rDesk app.
#[derive(Debug)]
pub enum ServiceEvent {
    Connected,
    Disconnected,
    Status(ServiceStatus),
    Config(UiConfig),
    ApprovalRequest {
        request_id: String,
        peer: String,
        name: String,
        code: String,
    },
    ApprovalClosed(String),
    Error(String),
    ConfigResult(Result<(UiConfig, bool), String>),
    PasswordResult(Result<UiConfig, String>),
    MasterPasswordResult(Result<UiConfig, String>),
    RestartResult(Result<(), String>),
    UpdateInstallResult(Result<(), String>),
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Mutex;

    use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::ClientOptions;
    use tokio::sync::{oneshot, Notify};

    use rdesk_core::ipc::{UiEvent, UiRequest, UI_PIPE};

    pub struct ServiceClient {
        tx: mpsc::UnboundedSender<UiRequest>,
        status: Arc<Mutex<Option<ServiceStatus>>>,
        config: Arc<Mutex<Option<UiConfig>>>,
        connected: Arc<AtomicBool>,
        ready: Arc<Notify>,
        request_seq: AtomicU64,
        pending_passwords: Mutex<HashMap<String, oneshot::Sender<Result<UiConfig, String>>>>,
        pending_master_passwords: Mutex<HashMap<String, oneshot::Sender<Result<UiConfig, String>>>>,
        pending_config: Mutex<HashMap<String, oneshot::Sender<Result<(UiConfig, bool), String>>>>,
        pending_restart: Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>,
        pending_updates: Mutex<HashMap<String, oneshot::Sender<Result<(), String>>>>,
        event_tx: mpsc::UnboundedSender<ServiceEvent>,
        ctx: egui::Context,
    }

    impl ServiceClient {
        pub fn start(
            ctx: egui::Context,
            event_tx: mpsc::UnboundedSender<ServiceEvent>,
        ) -> Arc<Self> {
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
                event_tx,
                ctx,
            });
            let task_client = client.clone();
            let _ = std::thread::Builder::new()
                .name("rdesk-service-client".to_string())
                .spawn(move || {
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime.block_on(run(task_client, rx)),
                        Err(err) => {
                            eprintln!("rdesk: could not start service client runtime: {err}")
                        }
                    }
                });
            client
        }

        fn emit(&self, event: ServiceEvent) {
            let _ = self.event_tx.send(event);
            self.ctx.request_repaint();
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
                let notified = self.ready.notified();
                if self.status().is_some() && self.config().is_some() {
                    return;
                }
                let _ = tokio::time::timeout(remaining, notified).await;
            }
        }

        /// Blocking variant used once during app construction so the initial
        /// config/status are available before the first frame.
        pub fn wait_ready_blocking(&self, timeout: Duration) {
            let deadline = std::time::Instant::now() + timeout;
            loop {
                if self.status().is_some() && self.config().is_some() {
                    return;
                }
                if !self.connected() && !service_running() {
                    return;
                }
                if std::time::Instant::now() >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }

        pub fn respond_approval(&self, request_id: &str, accepted: bool) {
            let _ = self.tx.send(UiRequest::RespondApproval {
                request_id: request_id.to_string(),
                accepted,
            });
        }

        fn next_request_id(&self) -> String {
            format!(
                "{}-{}",
                std::process::id(),
                self.request_seq.fetch_add(1, Ordering::Relaxed)
            )
        }

        pub async fn set_password(&self, password: String) -> Result<UiConfig, String> {
            if !self.connected() {
                return Err("The rDesk Windows service is not connected.".to_string());
            }
            let request_id = self.next_request_id();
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

        pub async fn set_master_password(&self, password: String) -> Result<UiConfig, String> {
            if !self.connected() {
                return Err("The rDesk Windows service is not connected.".to_string());
            }
            let request_id = self.next_request_id();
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
                    Err(
                        "Timed out waiting for the service to change the master password."
                            .to_string(),
                    )
                }
            }
        }

        pub async fn set_config(&self, config: UiConfig) -> Result<(UiConfig, bool), String> {
            if !self.connected() {
                return Err("The rDesk Windows service is not connected.".to_string());
            }
            let request_id = self.next_request_id();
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

        pub async fn restart(&self) -> Result<(), String> {
            if !self.connected() {
                return Err("The rDesk Windows service is not connected.".to_string());
            }
            let request_id = self.next_request_id();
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

        pub async fn install_update_now(&self) -> Result<(), String> {
            if !self.connected() {
                return Err("The rDesk Windows service is not connected.".to_string());
            }
            let request_id = self.next_request_id();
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

    async fn run(client: Arc<ServiceClient>, mut rx: mpsc::UnboundedReceiver<UiRequest>) {
        let mut had_connection = false;
        loop {
            let Some(pipe) = connect(had_connection).await else {
                client.connected.store(false, Ordering::Relaxed);
                client.ready.notify_waiters();
                if had_connection {
                    client.emit(ServiceEvent::Disconnected);
                }
                return;
            };
            had_connection = true;
            client.connected.store(true, Ordering::Relaxed);
            client.emit(ServiceEvent::Connected);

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
                                    handle_event(&client, event);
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
            let message = "The rDesk Windows service disconnected. Reconnecting…".to_string();
            if let Ok(mut pending) = client.pending_passwords.lock() {
                for (_, sender) in pending.drain() {
                    let _ = sender.send(Err(message.clone()));
                }
            }
            if let Ok(mut pending) = client.pending_master_passwords.lock() {
                for (_, sender) in pending.drain() {
                    let _ = sender.send(Err(message.clone()));
                }
            }
            if let Ok(mut pending) = client.pending_config.lock() {
                for (_, sender) in pending.drain() {
                    let _ = sender.send(Err(message.clone()));
                }
            }
            if let Ok(mut pending) = client.pending_restart.lock() {
                for (_, sender) in pending.drain() {
                    let _ = sender.send(Err(message.clone()));
                }
            }
            if let Ok(mut pending) = client.pending_updates.lock() {
                for (_, sender) in pending.drain() {
                    let _ = sender.send(Err(message.clone()));
                }
            }
            client.emit(ServiceEvent::Error(
                "The rDesk Windows service disconnected. Reconnecting…".to_string(),
            ));
        }
    }

    async fn connect(
        after_disconnect: bool,
    ) -> Option<tokio::net::windows::named_pipe::NamedPipeClient> {
        let mut failures = 0u32;
        let deadline =
            after_disconnect.then(|| tokio::time::Instant::now() + Duration::from_secs(30));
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

    fn handle_event(client: &ServiceClient, event: UiEvent) {
        match event {
            UiEvent::Status { status } => {
                if let Ok(mut slot) = client.status.lock() {
                    *slot = Some(status.clone());
                }
                client.ready.notify_waiters();
                client.emit(ServiceEvent::Status(status));
            }
            UiEvent::Config { config } => {
                if let Ok(mut slot) = client.config.lock() {
                    *slot = Some(config.clone());
                }
                client.ready.notify_waiters();
                client.emit(ServiceEvent::Config(config));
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
                client.emit(ServiceEvent::Config(config.clone()));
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
                client.emit(ServiceEvent::Config(config.clone()));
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
                client.emit(ServiceEvent::Config(config.clone()));
                if let Ok(mut pending) = client.pending_master_passwords.lock() {
                    if let Some(sender) = pending.remove(&request_id) {
                        let _ = sender.send(Ok(config));
                    }
                }
            }
            UiEvent::RequestError {
                request_id,
                message,
            } => {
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
                            let _ = sender.send(Err(message.clone()));
                            resolved = true;
                        }
                    }
                }
                if !resolved {
                    if let Ok(mut pending) = client.pending_updates.lock() {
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
            } => client.emit(ServiceEvent::ApprovalRequest {
                request_id,
                peer,
                name,
                code,
            }),
            UiEvent::ApprovalClosed { request_id } => {
                client.emit(ServiceEvent::ApprovalClosed(request_id));
            }
            UiEvent::Error { message } => client.emit(ServiceEvent::Error(message)),
        }
    }

    fn service_running() -> bool {
        use windows_sys::Win32::System::Services::{
            CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
            SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
            SERVICE_START_PENDING, SERVICE_STATUS_PROCESS,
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

    async fn write_json<W: AsyncWrite + Unpin>(
        write: &mut W,
        request: &UiRequest,
    ) -> Result<(), ()> {
        let mut line = serde_json::to_vec(request).map_err(|_| ())?;
        line.push(b'\n');
        write.write_all(&line).await.map_err(|_| ())?;
        write.flush().await.map_err(|_| ())
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub struct ServiceClient;

    impl ServiceClient {
        pub fn start(
            _ctx: egui::Context,
            _event_tx: mpsc::UnboundedSender<ServiceEvent>,
        ) -> Arc<Self> {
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
        pub fn wait_ready_blocking(&self, _timeout: Duration) {}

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
}

pub use platform::ServiceClient;
