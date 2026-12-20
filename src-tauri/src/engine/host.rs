use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::AppHandle;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::engine::capture::Monitor;
use crate::engine::discovery;
use crate::engine::events::{HostEvents, HostStatusUpdate};
use crate::engine::relay::{self, RelayConfig};
use crate::engine::BoxedIo;
use crate::state::TauriHostEvents;
use rdesk_core::host::SessionConfig;

pub use rdesk_core::host::monitor_label;

#[derive(Clone)]
pub struct HostConfig {
    pub id: String,
    pub password: Arc<Mutex<String>>,
    pub master_password: Arc<Mutex<Option<String>>>,
    pub hostname: String,
    pub port: u16,
    pub discovery_port: u16,
    pub monitor: Monitor,
    pub allow_input: Arc<AtomicBool>,
    pub allow_multiple: Arc<AtomicBool>,
    pub relay: Option<RelayConfig>,
}

const MAX_VIEWERS: usize = 4;

struct ActiveSession {
    id: u64,
    cancel: CancellationToken,
    interactive: bool,
    peer: String,
    monitor: String,
}

pub async fn run(
    app: AppHandle,
    cfg: HostConfig,
    listener: TcpListener,
    cancel: CancellationToken,
) {
    let active: Arc<Mutex<Vec<ActiveSession>>> = Arc::new(Mutex::new(Vec::new()));
    let next_id = Arc::new(AtomicU64::new(1));
    let events: Arc<dyn HostEvents> = Arc::new(TauriHostEvents::new(app.clone()));

    let discovery_token = cancel.child_token();
    let discovery_cfg = discovery::AnnouncementConfig {
        id: cfg.id.clone(),
        hostname: cfg.hostname.clone(),
        port: cfg.port,
        discovery_port: cfg.discovery_port,
    };
    let discovery_events = events.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = discovery::announce_loop(discovery_cfg, discovery_token).await {
            discovery_events.error(format!("LAN discovery is unavailable: {err}"));
        }
    });

    let (relay_tx, mut relay_rx) = mpsc::channel::<(BoxedIo, String)>(4);
    if let Some(relay_cfg) = cfg.relay.clone() {
        let relay_app = app.clone();
        let relay_id = cfg.id.clone();
        let relay_token = cancel.child_token();
        tauri::async_runtime::spawn(async move {
            relay::host_loop(relay_app, relay_cfg, relay_id, cfg.port, relay_tx, relay_token).await;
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
                        events.error(format!("Could not accept a viewer: {err}"));
                        continue;
                    }
                };
                let _ = stream.set_nodelay(true);

                let _ = spawn_session(
                    events.clone(),
                    cfg.clone(),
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
                    cfg.clone(),
                    io,
                    peer,
                    cancel.clone(),
                    active.clone(),
                    next_id.clone(),
                ) {
                    queue_relay_session(
                        events.clone(),
                        cfg.clone(),
                        io,
                        label,
                        cancel.clone(),
                        active.clone(),
                        next_id.clone(),
                    );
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
}

fn spawn_session(
    events: Arc<dyn HostEvents>,
    cfg: HostConfig,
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
            monitor: monitor_label(&cfg.monitor),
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
    let session_allow_input = session_cfg.allow_input.clone();
    let active_ref = active.clone();
    let log_peer = peer.clone();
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
        let (remaining, view_only_fallback) = {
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
            (sessions.len(), fallback)
        };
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

fn queue_relay_session(
    events: Arc<dyn HostEvents>,
    cfg: HostConfig,
    io: BoxedIo,
    peer: String,
    cancel: CancellationToken,
    active: Arc<Mutex<Vec<ActiveSession>>>,
    next_id: Arc<AtomicU64>,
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
                events.clone(),
                cfg.clone(),
                stream,
                peer.clone(),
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
