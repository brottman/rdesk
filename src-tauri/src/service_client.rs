use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::ClientOptions;
use tokio::sync::{mpsc, Notify};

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
    attempted: Arc<AtomicBool>,
    ready: Arc<Notify>,
}

impl ServiceClient {
    pub fn start(app: AppHandle) -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let client = Arc::new(Self {
            tx,
            status: Arc::new(Mutex::new(None)),
            config: Arc::new(Mutex::new(None)),
            connected: Arc::new(AtomicBool::new(false)),
            attempted: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(Notify::new()),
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

    /// Waits for the initial status/config. Returns immediately when the
    /// service is absent after the connection attempts finish.
    pub async fn wait_ready(&self, timeout: Duration) {
        if self.status().is_some() || self.config().is_some() {
            return;
        }
        if self.attempted.load(Ordering::Relaxed) && !self.connected() {
            return;
        }
        let _ = tokio::time::timeout(timeout, self.ready.notified()).await;
    }

    pub fn respond_approval(&self, request_id: &str, accepted: bool) {
        let _ = self.tx.send(UiRequest::RespondApproval {
            request_id: request_id.to_string(),
            accepted,
        });
    }
}

async fn run(
    app: AppHandle,
    client: Arc<ServiceClient>,
    rx: mpsc::UnboundedReceiver<UiRequest>,
) {
    let mut pipe = None;
    for _ in 0..3 {
        match ClientOptions::new().open(UI_PIPE) {
            Ok(candidate) => {
                pipe = Some(candidate);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(150)).await,
        }
    }

    let Some(pipe) = pipe else {
        // No service installed. Let the boot commands proceed in portable mode.
        client.attempted.store(true, Ordering::Relaxed);
        client.ready.notify_waiters();
        return;
    };

    client.connected.store(true, Ordering::Relaxed);
    client.attempted.store(true, Ordering::Relaxed);
    client.ready.notify_waiters();

    let (read, mut write) = tokio::io::split(pipe);
    let mut requests = rx;
    let writer = tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            if write_json(&mut write, &request).await.is_err() {
                break;
            }
        }
    });

    let _ = client.tx.send(UiRequest::Status);
    let _ = client.tx.send(UiRequest::GetConfig);

    let mut lines = BufReader::new(read).lines();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) => {
                if let Ok(event) = serde_json::from_str::<UiEvent>(&line) {
                    handle_event(&app, &client, event);
                }
            }
            _ => break,
        }
    }

    client.connected.store(false, Ordering::Relaxed);
    writer.abort();
    let _ = app.emit(
        "host-error",
        "The rDesk Windows service disconnected.".to_string(),
    );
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
