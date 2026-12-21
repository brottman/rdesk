//! In-process host runtime for rDesk.
//!
//! This is the in-process host runtime: it
//! owns the listener, discovery announcer, relay registration, and one host
//! session per viewer, forwarding status and approval prompts to egui over a
//! channel.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use rdesk_core::capture::Monitor;
use rdesk_core::events::{ApprovalRequest, HostEvents, HostIndicatorUpdate, HostStatusUpdate};
use rdesk_core::host::SessionConfig;
use rdesk_core::io::BoxedIo;
use rdesk_core::relay::{self, RelayConfig, RelayHostEvents};

const MAX_VIEWERS: usize = 4;

#[derive(Debug)]
pub enum HostEvent {
    Log(String),
    Error(String),
    Status(HostStatusUpdate),
    Indicator(HostIndicatorUpdate),
    Relay(bool),
    Approval {
        request_id: String,
        peer: String,
        name: String,
        code: String,
        decision: oneshot::Sender<bool>,
    },
    ApprovalClosed(String),
    UpdateInstalling(String),
}

#[derive(Clone)]
struct HostEventSender {
    tx: mpsc::UnboundedSender<HostEvent>,
    ctx: Option<egui::Context>,
}

impl HostEventSender {
    fn send(&self, event: HostEvent) -> bool {
        let sent = self.tx.send(event).is_ok();
        if sent {
            if let Some(ctx) = self.ctx.as_ref() {
                ctx.request_repaint();
            }
        }
        sent
    }
}

#[derive(Clone)]
pub struct HostLaunch {
    pub id: String,
    pub password: String,
    pub master_password: Option<String>,
    pub hostname: String,
    pub port: u16,
    pub discovery_port: u16,
    pub monitor: Monitor,
    pub allow_input: bool,
    pub allow_multiple: bool,
    pub relay: Option<RelayConfig>,
}

pub struct HostHandle {
    cancel: CancellationToken,
    thread: Option<JoinHandle<()>>,
    password: Arc<Mutex<String>>,
    master_password: Arc<Mutex<Option<String>>>,
    allow_multiple: Arc<AtomicBool>,
}

impl HostHandle {
    pub fn start(
        launch: HostLaunch,
        events: mpsc::UnboundedSender<HostEvent>,
        wake: Option<egui::Context>,
    ) -> Result<(Self, u16), String> {
        let events = HostEventSender {
            tx: events,
            ctx: wake,
        };
        let cancel = CancellationToken::new();
        let thread_cancel = cancel.clone();
        let password = Arc::new(Mutex::new(launch.password.clone()));
        let master_password = Arc::new(Mutex::new(launch.master_password.clone()));
        let allow_multiple = Arc::new(AtomicBool::new(launch.allow_multiple));
        let thread_password = password.clone();
        let thread_master_password = master_password.clone();
        let thread_allow_multiple = allow_multiple.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<u16, String>>(1);
        let thread = std::thread::Builder::new()
            .name("rdesk-host".to_string())
            .spawn(move || {
                let workers = std::thread::available_parallelism()
                    .map(|count| count.get().clamp(2, 4))
                    .unwrap_or(2);
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(workers)
                    .thread_name("rdesk-host")
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let _ =
                            ready_tx.send(Err(format!("could not start the host runtime: {err}")));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match TcpListener::bind(("0.0.0.0", launch.port)).await {
                        Ok(listener) => listener,
                        Err(err) => {
                            let _ = ready_tx.send(Err(format!(
                                "Could not listen on port {}: {err}",
                                launch.port
                            )));
                            return;
                        }
                    };
                    let port = match listener.local_addr() {
                        Ok(addr) => addr.port(),
                        Err(err) => {
                            let _ = ready_tx
                                .send(Err(format!("Could not read the listening port: {err}")));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(port));
                    run_host(
                        launch,
                        listener,
                        thread_cancel,
                        events,
                        thread_password,
                        thread_master_password,
                        thread_allow_multiple,
                    )
                    .await;
                });
            })
            .map_err(|err| format!("could not start host thread: {err}"))?;
        let port = ready_rx
            .recv()
            .map_err(|_| "host thread stopped before binding".to_string())??;
        Ok((
            Self {
                cancel,
                thread: Some(thread),
                password,
                master_password,
                allow_multiple,
            },
            port,
        ))
    }

    pub fn set_password(&self, password: String) {
        if let Ok(mut current) = self.password.lock() {
            *current = password;
        }
    }

    pub fn set_master_password(&self, master_password: Option<String>) {
        if let Ok(mut current) = self.master_password.lock() {
            *current = master_password;
        }
    }

    pub fn set_allow_multiple(&self, allow_multiple: bool) {
        self.allow_multiple.store(allow_multiple, Ordering::Relaxed);
    }

    pub fn stop(&mut self) {
        self.cancel.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for HostHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct ChannelHostEvents {
    events: HostEventSender,
}

impl HostEvents for ChannelHostEvents {
    fn log(&self, message: String) {
        self.events.send(HostEvent::Log(message));
    }

    fn error(&self, message: String) {
        self.events.send(HostEvent::Error(message));
    }

    fn status(&self, update: HostStatusUpdate) {
        self.events.send(HostEvent::Status(update));
    }

    fn indicator(&self, update: HostIndicatorUpdate) {
        self.events.send(HostEvent::Indicator(update));
    }

    fn open_approval(&self, request: ApprovalRequest) -> Result<oneshot::Receiver<bool>, String> {
        let (sender, receiver) = oneshot::channel();
        if self.events.send(HostEvent::Approval {
            request_id: request.request_id,
            peer: request.peer,
            name: request.name,
            code: request.code,
            decision: sender,
        }) {
            Ok(receiver)
        } else {
            Err("the UI is no longer listening for approvals".to_string())
        }
    }

    fn close_approval(&self, request_id: &str) {
        self.events
            .send(HostEvent::ApprovalClosed(request_id.to_string()));
    }

    fn request_update(&self) -> Result<(), String> {
        #[cfg(windows)]
        {
            let events = self.events.clone();
            std::thread::spawn(move || match crate::updates::install_remote_update() {
                Ok(message) => {
                    events.send(HostEvent::Log(format!("remote update: {message}")));
                    events.send(HostEvent::UpdateInstalling(message));
                }
                Err(err) => {
                    events.send(HostEvent::Log(format!("remote update failed: {err}")));
                    events.send(HostEvent::Error(format!("Remote update failed: {err}")));
                }
            });
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err(
                "This host cannot self-update on this platform; update rDesk with its package manager"
                    .to_string(),
            )
        }
    }

    fn request_restart(&self) -> Result<(), String> {
        rdesk_core::power::request_restart()
    }

    fn request_windows_update(&self) -> Result<String, String> {
        let message =
            "Windows Update requires the installed rDesk Windows service on this host".to_string();
        self.events.send(HostEvent::Log(format!(
            "Windows Update rejected: {message}"
        )));
        Err(message)
    }
}

struct ChannelRelayEvents {
    events: HostEventSender,
}

impl RelayHostEvents for ChannelRelayEvents {
    fn online(&self, online: bool) {
        self.events.send(HostEvent::Relay(online));
    }

    fn log(&self, message: String) {
        self.events.send(HostEvent::Log(message));
    }

    fn error(&self, message: String) {
        self.events.send(HostEvent::Error(message));
    }
}

struct ActiveSession {
    id: u64,
    cancel: CancellationToken,
    interactive: bool,
    peer: String,
    monitor: String,
}

async fn run_host(
    launch: HostLaunch,
    listener: TcpListener,
    cancel: CancellationToken,
    event_tx: HostEventSender,
    password: Arc<Mutex<String>>,
    master_password: Arc<Mutex<Option<String>>>,
    allow_multiple: Arc<AtomicBool>,
) {
    let active: Arc<Mutex<Vec<ActiveSession>>> = Arc::new(Mutex::new(Vec::new()));
    let next_id = Arc::new(AtomicU64::new(1));
    let events: Arc<dyn HostEvents> = Arc::new(ChannelHostEvents {
        events: event_tx.clone(),
    });

    let allow_input = Arc::new(AtomicBool::new(launch.allow_input));

    let discovery_token = cancel.child_token();
    let discovery_cfg = rdesk_core::discovery::AnnouncementConfig {
        id: launch.id.clone(),
        hostname: launch.hostname.clone(),
        port: listener
            .local_addr()
            .map(|addr| addr.port())
            .unwrap_or(launch.port),
        discovery_port: launch.discovery_port,
    };
    let discovery_events = events.clone();
    tokio::spawn(async move {
        if let Err(err) = rdesk_core::discovery::announce_loop(discovery_cfg, discovery_token).await
        {
            discovery_events.error(format!("LAN discovery is unavailable: {err}"));
        }
    });

    let (relay_tx, mut relay_rx) = mpsc::channel::<(BoxedIo, String)>(4);
    if let Some(relay_cfg) = launch.relay.clone() {
        let relay_events: Arc<dyn RelayHostEvents> = Arc::new(ChannelRelayEvents {
            events: event_tx.clone(),
        });
        let relay_token = cancel.child_token();
        let relay_id = launch.id.clone();
        let relay_port = launch.port;
        tokio::spawn(async move {
            relay::host_loop(
                relay_cfg,
                relay_id,
                rdesk_core::util::hostname(),
                rdesk_core::APP_VERSION.to_string(),
                relay_port,
                relay_tx,
                relay_token,
                relay_events,
            )
            .await;
        });
    } else {
        drop(relay_tx);
    }

    let host_cfg = SessionLaunch {
        id: launch.id.clone(),
        password: password.clone(),
        master_password: master_password.clone(),
        hostname: launch.hostname.clone(),
        monitor: launch.monitor.clone(),
        allow_input: allow_input.clone(),
        allow_multiple: allow_multiple.clone(),
    };

    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let (stream, addr) = match accepted {
                    Ok(value) => value,
                    Err(err) => {
                        events.error(format!("Could not accept a viewer: {err}"));
                        continue;
                    }
                };
                let _ = stream.set_nodelay(true);
                let _ = spawn_session(
                    events.clone(),
                    host_cfg.clone(),
                    Box::new(stream),
                    addr.to_string(),
                    cancel.clone(),
                    active.clone(),
                    next_id.clone(),
                );
            }
            Some((io, peer)) = relay_rx.recv() => {
                let label = peer.clone();
                if let Err(io) = spawn_session(
                    events.clone(),
                    host_cfg.clone(),
                    io,
                    peer,
                    cancel.clone(),
                    active.clone(),
                    next_id.clone(),
                ) {
                    let cfg = host_cfg.clone();
                    let events = events.clone();
                    let cancel = cancel.clone();
                    let active = active.clone();
                    let next_id = next_id.clone();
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
                                events.clone(),
                                cfg.clone(),
                                stream,
                                label.clone(),
                                cancel.clone(),
                                active.clone(),
                                next_id.clone(),
                            ) {
                                Ok(()) => return,
                                Err(stream) => pending = Some(stream),
                            }
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    });
                }
            }
        }
    }

    let sessions: Vec<ActiveSession> = active
        .lock()
        .expect("active session lock poisoned")
        .drain(..)
        .collect();
    for session in sessions {
        session.cancel.cancel();
    }
    events.status(HostStatusUpdate::Stopped);
    event_tx.send(HostEvent::Relay(false));
}

#[derive(Clone)]
struct SessionLaunch {
    id: String,
    password: Arc<Mutex<String>>,
    master_password: Arc<Mutex<Option<String>>>,
    hostname: String,
    monitor: Monitor,
    allow_input: Arc<AtomicBool>,
    allow_multiple: Arc<AtomicBool>,
}

fn spawn_session(
    events: Arc<dyn HostEvents>,
    cfg: SessionLaunch,
    io: BoxedIo,
    peer: String,
    cancel: CancellationToken,
    active: Arc<Mutex<Vec<ActiveSession>>>,
    next_id: Arc<AtomicU64>,
) -> Result<(), BoxedIo> {
    let session_cancel = cancel.child_token();
    let id = next_id.fetch_add(1, Ordering::Relaxed);
    let interactive;
    {
        let mut sessions = active.lock().expect("active session lock poisoned");
        if !sessions.is_empty() && !cfg.allow_multiple.load(Ordering::Relaxed) {
            return Err(io);
        }
        if sessions.len() >= MAX_VIEWERS {
            return Err(io);
        }
        interactive = !sessions.iter().any(|session| session.interactive);
        sessions.push(ActiveSession {
            id,
            cancel: session_cancel.clone(),
            interactive,
            peer: peer.clone(),
            monitor: rdesk_core::host::monitor_label(&cfg.monitor),
        });
    }

    let session_events = events.clone();
    let session_cfg = SessionConfig {
        id: cfg.id.clone(),
        password: cfg.password.clone(),
        master_password: cfg.master_password.clone(),
        hostname: cfg.hostname.clone(),
        monitor: cfg.monitor.clone(),
        allow_input: cfg.allow_input.clone(),
        view_only: !interactive,
        desktop_following: false,
    };
    let active_ref = active.clone();
    let log_peer = peer.clone();
    let session_allow_input = cfg.allow_input.clone();
    tokio::spawn(async move {
        let result = rdesk_core::host::session(
            session_events.clone(),
            session_cfg,
            io,
            peer,
            session_cancel.clone(),
        )
        .await;
        if result.is_ok() {
            session_events.log(format!("host session ended: {log_peer}"));
        }
        if let Err(err) = result {
            if !session_cancel.is_cancelled() {
                session_events.error(err);
            }
        }
        let (remaining, view_only_fallback, was_interactive) = {
            let mut sessions = active_ref.lock().expect("active session lock poisoned");
            let was_interactive = sessions
                .iter()
                .find(|session| session.id == id)
                .is_some_and(|session| session.interactive);
            sessions.retain(|session| session.id != id);
            let fallback = if was_interactive
                && !sessions.is_empty()
                && !sessions.iter().any(|session| session.interactive)
            {
                sessions
                    .first()
                    .map(|session| (session.peer.clone(), session.monitor.clone()))
            } else {
                None
            };
            (sessions.len(), fallback, was_interactive)
        };
        if was_interactive {
            session_events.indicator(HostIndicatorUpdate::Hidden);
        }
        if remaining == 0 {
            session_events.status(HostStatusUpdate::Disconnected {
                allow_input: session_allow_input.load(Ordering::Relaxed),
            });
        } else if let Some((peer, monitor)) = view_only_fallback {
            session_events.status(HostStatusUpdate::Connected {
                peer,
                monitor,
                allow_input: false,
            });
        }
    });
    Ok(())
}
