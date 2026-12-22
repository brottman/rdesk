//! rDesk relay server.
//!
//! The relay lets a host behind NAT accept sessions without opening an inbound
//! port. It never sees plaintext: the host and viewer keep running the normal
//! rDesk handshake (X25519 + AES-256-GCM) inside the tunnel.
//!
//! Topology:
//!
//! ```text
//! host  --(outbound wss)-->  /host      control: registration + session tokens
//! host  --(outbound wss)-->  /data      one data tunnel per viewer
//! viewer --(outbound wss)--> /connect   pairing request
//! viewer --(outbound wss)--> /presence  online check
//! viewer --(outbound wss)--> /devices   list every registered host
//! viewer ------------------> /connect   held open, becomes the other half
//! ```
//!
//! Run it behind a TLS terminator (Caddy, nginx, or a load balancer). The
//! binary itself speaks plain WebSocket; it is meant to bind to loopback.
//!
//! Environment:
//!   RELAY_BIND              listen address (default 127.0.0.1:8790)
//!   RELAY_SECRET            shared secret required from every client
//!   RELAY_ALLOW_ANONYMOUS   1 to run without a secret (local testing only)
//!   RELAY_MAX_PER_IP        concurrent sockets per source IP (default 24)
//!   RELAY_MAX_CONNECTIONS   concurrent sockets total (default 2048)

use std::collections::HashMap;
use std::env;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_hdr_async, WebSocketStream};

type Ws = WebSocketStream<TcpStream>;

const PAIR_TIMEOUT: Duration = Duration::from_secs(30);
const PENDING_TTL: Duration = Duration::from_secs(90);
const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
const CONTROL_QUEUE: usize = 4;
/// Matches the host-side four-viewer cap. The relay refuses a fifth pairing
/// with a clear error instead of letting the host drop it mid-handshake.
const MAX_SESSIONS_PER_HOST: usize = 4;

struct Settings {
    bind: String,
    secret: String,
    max_per_ip: usize,
    max_connections: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Host,
    Connect,
    Data,
    Presence,
    Devices,
}

struct RequestInfo {
    role: Role,
    value: String,
    name: String,
    version: String,
    addrs: Vec<String>,
}

struct HostSlot {
    generation: u64,
    control: mpsc::Sender<ControlMsg>,
    active_sessions: usize,
    name: String,
    version: String,
    addrs: Vec<String>,
}

struct TokenOwner {
    host_id: String,
    generation: u64,
}

enum ControlMsg {
    Session(String),
}

struct PendingViewer {
    host_id: String,
    generation: u64,
    created: Instant,
    sender: oneshot::Sender<HostData>,
}

struct HostData {
    sink: SplitSink<Ws, Message>,
    stream: SplitStream<Ws>,
}

#[derive(Default)]
struct Registry {
    hosts: HashMap<String, HostSlot>,
    pending: HashMap<String, PendingViewer>,
    /// Every issued session token until its viewer/session finishes. Keeping
    /// this separate from `pending` makes cleanup idempotent once a data
    /// channel has taken the token out of the waiting list.
    tokens: HashMap<String, TokenOwner>,
    connections: usize,
    per_ip: HashMap<IpAddr, usize>,
    sequence: u64,
}

struct Shared {
    secret: String,
    max_per_ip: usize,
    max_connections: usize,
    registry: Mutex<Registry>,
}

impl Shared {
    fn try_acquire(&self, ip: IpAddr) -> bool {
        let mut registry = self.registry.lock().expect("registry lock poisoned");
        if registry.connections >= self.max_connections {
            return false;
        }
        let count = registry.per_ip.entry(ip).or_insert(0);
        if *count >= self.max_per_ip {
            return false;
        }
        *count += 1;
        registry.connections += 1;
        true
    }

    fn release(&self, ip: IpAddr) {
        let mut registry = self.registry.lock().expect("registry lock poisoned");
        registry.connections = registry.connections.saturating_sub(1);
        if let Some(count) = registry.per_ip.get_mut(&ip) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                registry.per_ip.remove(&ip);
            }
        }
    }
}

struct ConnectionGuard {
    shared: Arc<Shared>,
    ip: IpAddr,
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.shared.release(self.ip);
    }
}

#[tokio::main]
async fn main() {
    let settings = match load_settings() {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("rdesk-relay: {message}");
            std::process::exit(2);
        }
    };

    let listener = match TcpListener::bind(&settings.bind).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("rdesk-relay: could not listen on {}: {err}", settings.bind);
            std::process::exit(1);
        }
    };

    if settings.secret.is_empty() {
        eprintln!(
            "rdesk-relay: WARNING: running without RELAY_SECRET. Anyone who can reach this port can register device IDs. Use this for local testing only."
        );
    }

    let shared = Arc::new(Shared {
        secret: settings.secret,
        max_per_ip: settings.max_per_ip,
        max_connections: settings.max_connections,
        registry: Mutex::new(Registry::default()),
    });

    spawn_sweeper(shared.clone());

    log(&format!("listening on {}", settings.bind));

    loop {
        let (stream, addr) = match listener.accept().await {
            Ok(value) => value,
            Err(err) => {
                eprintln!("rdesk-relay: accept failed: {err}");
                continue;
            }
        };

        if !shared.try_acquire(addr.ip()) {
            drop(stream);
            continue;
        }

        let shared_task = shared.clone();
        tokio::spawn(async move {
            let _guard = ConnectionGuard {
                shared: shared_task.clone(),
                ip: addr.ip(),
            };
            serve(stream, addr, shared_task).await;
        });
    }
}

fn load_settings() -> Result<Settings, String> {
    let bind = env::var("RELAY_BIND").unwrap_or_else(|_| "127.0.0.1:8790".to_string());
    bind.parse::<SocketAddr>()
        .map_err(|_| format!("RELAY_BIND is not a valid socket address: {bind}"))?;

    let secret = env::var("RELAY_SECRET").unwrap_or_default();
    let allow_anonymous = matches!(env::var("RELAY_ALLOW_ANONYMOUS").ok().as_deref(), Some("1"));
    if secret.is_empty() && !allow_anonymous {
        return Err(
            "set RELAY_SECRET to a long random value (or RELAY_ALLOW_ANONYMOUS=1 for local testing only)"
                .to_string(),
        );
    }
    if !secret.is_empty() && secret.len() < 16 {
        return Err("RELAY_SECRET must be at least 16 characters".to_string());
    }

    let max_per_ip = parse_env("RELAY_MAX_PER_IP", 24)?;
    let max_connections = parse_env("RELAY_MAX_CONNECTIONS", 2048)?;

    Ok(Settings {
        bind,
        secret,
        max_per_ip,
        max_connections,
    })
}

fn parse_env(name: &str, fallback: usize) -> Result<usize, String> {
    match env::var(name) {
        Ok(value) => value
            .parse::<usize>()
            .map_err(|_| format!("{name} must be a positive number")),
        Err(_) => Ok(fallback),
    }
}

fn spawn_sweeper(shared: Arc<Shared>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(SWEEP_INTERVAL);
        loop {
            ticker.tick().await;
            let mut registry = shared.registry.lock().expect("registry lock poisoned");
            let now = Instant::now();
            registry
                .pending
                .retain(|_, pending| now.duration_since(pending.created) < PENDING_TTL);
        }
    });
}

async fn serve(stream: TcpStream, addr: SocketAddr, shared: Arc<Shared>) {
    let info_slot: Arc<Mutex<Option<RequestInfo>>> = Arc::new(Mutex::new(None));
    let callback_slot = info_slot.clone();
    let secret = shared.secret.clone();
    // Pointer and key messages are small; Nagle would hold them behind the
    // delayed ACK and add tens of milliseconds to input.
    let _ = stream.set_nodelay(true);

    let accepted = accept_hdr_async(stream, move |request: &Request, response: Response| {
        match validate_request(request, &secret) {
            Ok(info) => {
                *callback_slot.lock().expect("request slot poisoned") = Some(info);
                Ok(response)
            }
            Err((status, message)) => {
                let mut response = ErrorResponse::new(Some(message.to_string()));
                *response.status_mut() = status;
                Err(response)
            }
        }
    })
    .await;

    let ws = match accepted {
        Ok(ws) => ws,
        Err(err) => {
            log(&format!("{addr}: handshake rejected: {err}"));
            return;
        }
    };

    let info = info_slot.lock().expect("request slot poisoned").take();
    let Some(info) = info else {
        log(&format!("{addr}: handshake completed without request info"));
        return;
    };

    match info.role {
        Role::Host => {
            log(&format!("{addr}: host registered for {}", info.value));
            run_host(
                ws,
                info.value,
                info.name,
                info.version,
                info.addrs,
                addr,
                shared,
            )
            .await;
            log(&format!("{addr}: host registration closed"));
        }
        Role::Connect => run_viewer(ws, info.value, addr, shared).await,
        Role::Data => run_data(ws, info.value, addr, shared).await,
        Role::Presence => run_presence(ws, info.value, addr, shared).await,
        Role::Devices => run_devices(ws, shared).await,
    }
}

fn validate_request(request: &Request, secret: &str) -> Result<RequestInfo, (StatusCode, &'static str)> {
    if !secret.is_empty() {
        let supplied = request
            .headers()
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or_default();
        if !constant_time_eq(supplied.as_bytes(), secret.as_bytes()) {
            return Err((StatusCode::UNAUTHORIZED, "Missing or invalid relay secret"));
        }
    }

    let path = request.uri().path();
    let query = request.uri().query();

    match path {
        "/host" | "/connect" | "/presence" => {
            let id = query_param(query, "id").unwrap_or_default();
            if !valid_id(&id) {
                return Err((StatusCode::BAD_REQUEST, "Invalid device ID"));
            }
            let (name, version) = if path == "/host" {
                (
                    sanitize_meta(&query_param(query, "name").unwrap_or_default(), 64),
                    sanitize_meta(&query_param(query, "version").unwrap_or_default(), 32),
                )
            } else {
                (String::new(), String::new())
            };
            let addrs = if path == "/host" {
                sanitize_addrs(&query_param(query, "addrs").unwrap_or_default())
            } else {
                Vec::new()
            };
            Ok(RequestInfo {
                role: match path {
                    "/host" => Role::Host,
                    "/connect" => Role::Connect,
                    _ => Role::Presence,
                },
                value: id,
                name,
                version,
                addrs,
            })
        }
        "/devices" => Ok(RequestInfo {
            role: Role::Devices,
            value: String::new(),
            name: String::new(),
            version: String::new(),
            addrs: Vec::new(),
        }),
        "/data" => {
            let token = query_param(query, "token").unwrap_or_default();
            if token.len() != 48 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err((StatusCode::BAD_REQUEST, "Invalid session token"));
            }
            Ok(RequestInfo {
                role: Role::Data,
                value: token,
                name: String::new(),
                version: String::new(),
                addrs: Vec::new(),
            })
        }
        _ => Err((StatusCode::NOT_FOUND, "Unknown relay endpoint")),
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 9
        && id.chars().all(|c| c.is_ascii_digit())
        && !id.starts_with('0')
}

fn query_param(query: Option<&str>, key: &str) -> Option<String> {
    query?.split('&').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name == key && !value.is_empty()).then(|| decode_query(value))
    })
}

/// Percent-decode a query value. Device names may contain spaces and other
/// characters that the client has to escape.
fn decode_query(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                decoded.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Device names and versions come from the client, so keep them bounded and
/// free of control characters before they are shown to other viewers.
fn sanitize_meta(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Advertised direct addresses are `host:port`, at most 8, and bounded so a
/// client cannot turn the device list into an arbitrary payload.
fn sanitize_addrs(raw: &str) -> Vec<String> {
    let mut addrs = Vec::new();
    for value in raw.split(',') {
        let value = value.trim();
        if value.is_empty() || value.len() > 80 || value.chars().any(char::is_control) {
            continue;
        }
        let Some((host, port)) = value.rsplit_once(':') else {
            continue;
        };
        if host.is_empty() || host.len() > 64 {
            continue;
        }
        let Ok(port) = port.parse::<u16>() else {
            continue;
        };
        if port < 1024 {
            continue;
        }
        addrs.push(format!("{host}:{port}"));
        if addrs.len() == 8 {
            break;
        }
    }
    addrs
}

async fn run_host(
    ws: Ws,
    id: String,
    name: String,
    version: String,
    addrs: Vec<String>,
    addr: SocketAddr,
    shared: Arc<Shared>,
) {
    let (mut sink, mut stream) = ws.split();
    let (control, mut commands) = mpsc::channel(CONTROL_QUEUE);

    // A service restart can leave the previous host control connection
    // half-open. Let the newest registration take over the ID instead of
    // refusing it; dropping the old sender closes that connection, and its
    // cleanup checks the generation so it cannot remove the new slot.
    let (generation, replaced) = {
        let mut registry = shared.registry.lock().expect("registry lock poisoned");
        let generation = registry.sequence;
        registry.sequence += 1;
        let replaced = registry
            .hosts
            .insert(
                id.clone(),
                HostSlot {
                    generation,
                    control,
                    active_sessions: 0,
                    name,
                    version,
                    addrs,
                },
            )
            .is_some();
        (generation, replaced)
    };
    if replaced {
        log(&format!("{addr}: host {id} replaced an existing registration"));
    }

    if sink.send(Message::text(r#"{"t":"ready"}"#)).await.is_err() {
        remove_host(&shared, &id, generation);
        return;
    }

    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    Some(ControlMsg::Session(token)) => {
                        let payload = json!({"t": "session", "token": token}).to_string();
                        if sink.send(Message::text(payload)).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            message = stream.next() => {
                match message {
                    Some(Ok(Message::Ping(payload))) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => {
                        log(&format!("{addr}: host control error: {err}"));
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    remove_host(&shared, &id, generation);
    let _ = sink.close().await;
}

async fn run_presence(ws: Ws, id: String, _addr: SocketAddr, shared: Arc<Shared>) {
    let (mut sink, mut stream) = ws.split();
    let online = {
        let registry = shared.registry.lock().expect("registry lock poisoned");
        registry.hosts.contains_key(&id)
    };
    let payload = json!({"t": "presence", "online": online}).to_string();
    let _ = sink.send(Message::text(payload)).await;
    let _ = sink.close().await;
    // Drain until the peer closes so the socket shuts down cleanly.
    let _ = timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = stream.next().await {}
    })
    .await;
}

/// Snapshot of every host currently registered with the relay, sorted by name.
/// Like the other endpoints it is behind the shared secret; the relay has no
/// per-device identity, so every client with the secret sees the same list.
async fn run_devices(ws: Ws, shared: Arc<Shared>) {
    let devices = {
        let registry = shared.registry.lock().expect("registry lock poisoned");
        let mut devices: Vec<_> = registry
            .hosts
            .iter()
            .map(|(id, host)| {
                json!({
                    "id": id,
                    "name": host.name,
                    "version": host.version,
                    "addrs": host.addrs,
                    "busy": host.active_sessions > 0,
                })
            })
            .collect();
        devices.sort_by_key(|device| {
            (
                device["name"].as_str().unwrap_or_default().to_lowercase(),
                device["id"].as_str().unwrap_or_default().to_string(),
            )
        });
        devices
    };

    let (mut sink, mut stream) = ws.split();
    let payload = json!({"t": "devices", "devices": devices}).to_string();
    let _ = sink.send(Message::text(payload)).await;
    let _ = sink.close().await;
    let _ = timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = stream.next().await {}
    })
    .await;
}

async fn run_viewer(ws: Ws, id: String, addr: SocketAddr, shared: Arc<Shared>) {
    let (mut sink, mut stream) = ws.split();

    enum Pair {
        Offline,
        Full,
        Ready {
            token: String,
            attach_rx: oneshot::Receiver<HostData>,
            control: mpsc::Sender<ControlMsg>,
        },
    }

    let pair = {
        let mut registry = shared.registry.lock().expect("registry lock poisoned");
        let host = registry
            .hosts
            .get(&id)
            .map(|host| (host.generation, host.active_sessions, host.control.clone()));

        match host {
            None => Pair::Offline,
            Some((_, active, _)) if active >= MAX_SESSIONS_PER_HOST => Pair::Full,
            Some((generation, _, control)) => {
                let token = random_hex(24);
                let (sender, receiver) = oneshot::channel();
                registry.pending.insert(
                    token.clone(),
                    PendingViewer {
                        host_id: id.clone(),
                        generation,
                        created: Instant::now(),
                        sender,
                    },
                );
                registry.tokens.insert(
                    token.clone(),
                    TokenOwner {
                        host_id: id.clone(),
                        generation,
                    },
                );
                if let Some(host) = registry.hosts.get_mut(&id) {
                    host.active_sessions += 1;
                }
                Pair::Ready {
                    token,
                    attach_rx: receiver,
                    control,
                }
            }
        }
    };

    let (token, attach_rx, control) = match pair {
        Pair::Offline => {
            refuse(sink, "That device is not connected to the relay.").await;
            return;
        }
        Pair::Full => {
            refuse(sink, "That device already has the maximum number of sessions.").await;
            return;
        }
        Pair::Ready {
            token,
            attach_rx,
            control,
        } => (token, attach_rx, control),
    };

    let sent = timeout(
        Duration::from_secs(5),
        control.send(ControlMsg::Session(token.clone())),
    )
    .await
    .map(|result| result.is_ok())
    .unwrap_or(false);

    if !sent {
        finish_session(&shared, &token);
        refuse(sink, "That device did not answer the relay.").await;
        return;
    }

    let host_data = match timeout(PAIR_TIMEOUT, attach_rx).await {
        Ok(Ok(data)) => data,
        _ => {
            finish_session(&shared, &token);
            refuse(sink, "The device did not open the relay session in time.").await;
            return;
        }
    };

    log(&format!("{addr}: paired with {id}"));

    if sink.send(Message::text(r#"{"t":"attached"}"#)).await.is_err() {
        finish_session(&shared, &token);
        return;
    }

    let mut host_sink = host_data.sink;
    let mut host_stream = host_data.stream;

    if host_sink
        .send(Message::text(r#"{"t":"attached"}"#))
        .await
        .is_err()
    {
        finish_session(&shared, &token);
        return;
    }

    splice(
        &mut host_sink,
        &mut host_stream,
        &mut sink,
        &mut stream,
    )
    .await;

    let _ = sink.close().await;
    let _ = host_sink.close().await;
    finish_session(&shared, &token);
    log(&format!("{addr}: session with {id} ended"));
}

async fn run_data(ws: Ws, token: String, addr: SocketAddr, shared: Arc<Shared>) {
    let pending = {
        let mut registry = shared.registry.lock().expect("registry lock poisoned");
        registry.pending.remove(&token)
    };

    let Some(pending) = pending else {
        let (mut sink, _) = ws.split();
        let _ = sink
            .send(Message::text(
                r#"{"t":"error","message":"This relay session is no longer available."}"#,
            ))
            .await;
        let _ = sink.close().await;
        return;
    };

    let (sink, stream) = ws.split();
    if pending.sender.send(HostData { sink, stream }).is_err() {
        log(&format!("{addr}: data channel arrived after the viewer left"));
        finish_session(&shared, &token);
    }
}

async fn splice(
    host_sink: &mut SplitSink<Ws, Message>,
    host_stream: &mut SplitStream<Ws>,
    viewer_sink: &mut SplitSink<Ws, Message>,
    viewer_stream: &mut SplitStream<Ws>,
) {
    loop {
        tokio::select! {
            message = host_stream.next() => {
                match message {
                    Some(Ok(Message::Binary(payload))) => {
                        if viewer_sink.send(Message::Binary(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = host_sink.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
            message = viewer_stream.next() => {
                match message {
                    Some(Ok(Message::Binary(payload))) => {
                        if host_sink.send(Message::Binary(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = viewer_sink.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

async fn refuse(mut sink: SplitSink<Ws, Message>, message: &str) {
    let payload = json!({"t": "error", "message": message}).to_string();
    let _ = sink.send(Message::text(payload)).await;
    let _ = sink.close().await;
}

fn remove_host(shared: &Shared, id: &str, generation: u64) {
    let mut registry = shared.registry.lock().expect("registry lock poisoned");
    if registry
        .hosts
        .get(id)
        .is_some_and(|host| host.generation == generation)
    {
        registry.hosts.remove(id);
    }
    // Dropping the sender wakes any viewer waiting for this host.
    registry
        .pending
        .retain(|_, pending| !(pending.host_id == id && pending.generation == generation));
    registry
        .tokens
        .retain(|_, owner| !(owner.host_id == id && owner.generation == generation));
}

fn finish_session(shared: &Shared, token: &str) {
    let mut registry = shared.registry.lock().expect("registry lock poisoned");
    if let Some(owner) = registry.tokens.remove(token) {
        if let Some(host) = registry.hosts.get_mut(&owner.host_id) {
            if host.generation == owner.generation {
                host.active_sessions = host.active_sessions.saturating_sub(1);
            }
        }
    }
    registry.pending.remove(token);
}

fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    use std::fmt::Write;

    let mut buffer = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buffer);
    let mut out = String::with_capacity(bytes * 2);
    for byte in buffer {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        difference |= a ^ b;
    }
    difference == 0
}

fn log(message: &str) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    eprintln!("[{stamp}] {message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tokio::net::TcpStream as TokioTcpStream;
    use tokio_tungstenite::tungstenite::Message as ClientMessage;
    use tokio_tungstenite::{connect_async, MaybeTlsStream};

    type ClientWs = WebSocketStream<MaybeTlsStream<TokioTcpStream>>;

    #[test]
    fn ids_must_match_the_client_format() {
        assert!(valid_id("123456789"));
        assert!(!valid_id("12345678"));
        assert!(!valid_id("012345678"));
        assert!(!valid_id("12345678a"));
    }

    #[test]
    fn query_parameters_are_extracted() {
        assert_eq!(
            query_param(Some("id=123456789"), "id").as_deref(),
            Some("123456789")
        );
        assert_eq!(query_param(Some("id="), "id"), None);
        assert_eq!(query_param(Some("token=abc&id=1"), "id").as_deref(), Some("1"));
        assert_eq!(query_param(None, "id"), None);
        assert_eq!(
            query_param(Some("name=DESK%20TOP&version=0.1.20"), "name").as_deref(),
            Some("DESK TOP")
        );
    }

    #[test]
    fn device_metadata_is_bounded() {
        assert_eq!(sanitize_meta("  FALCON  ", 64), "FALCON");
        assert_eq!(sanitize_meta("A\u{7}B", 64), "AB");
        assert_eq!(sanitize_meta(&"x".repeat(80), 64).chars().count(), 64);
        assert_eq!(
            sanitize_addrs("192.168.1.50:47100,100.64.0.2:47100, bad, 1.2.3.4:80"),
            vec![
                "192.168.1.50:47100".to_string(),
                "100.64.0.2:47100".to_string()
            ]
        );
    }

    #[test]
    fn secrets_are_compared_in_constant_time() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret2"));
    }

    async fn start_test_relay() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Shared {
            secret: String::new(),
            max_per_ip: 100,
            max_connections: 100,
            registry: Mutex::new(Registry::default()),
        });

        tokio::spawn(async move {
            loop {
                let Ok((stream, peer)) = listener.accept().await else {
                    break;
                };
                let shared = shared.clone();
                tokio::spawn(async move {
                    serve(stream, peer, shared).await;
                });
            }
        });

        address
    }

    async fn client(address: SocketAddr, path: &str) -> ClientWs {
        let url = format!("ws://{address}{path}");
        let (ws, _) = timeout(Duration::from_secs(5), connect_async(url.as_str()))
            .await
            .expect("connect timed out")
            .expect("connect failed");
        ws
    }

    async fn next_json(ws: &mut ClientWs) -> Value {
        loop {
            let message = timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("message timed out")
                .expect("socket closed")
                .expect("socket error");
            if let ClientMessage::Text(text) = message {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    async fn send_bytes(ws: &mut ClientWs, bytes: &[u8]) {
        ws.send(ClientMessage::Binary(bytes.to_vec().into()))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn host_and_viewer_pair_and_relay_bytes() {
        let address = start_test_relay().await;
        let id = "123456789";

        let mut probe = client(address, &format!("/presence?id={id}")).await;
        let offline = next_json(&mut probe).await;
        assert_eq!(offline["t"], "presence");
        assert_eq!(offline["online"], false);

        let mut host = client(address, &format!("/host?id={id}")).await;
        assert_eq!(next_json(&mut host).await["t"], "ready");

        let mut probe = client(address, &format!("/presence?id={id}")).await;
        assert_eq!(next_json(&mut probe).await["online"], true);

        let mut viewer = client(address, &format!("/connect?id={id}")).await;
        let session = next_json(&mut host).await;
        assert_eq!(session["t"], "session");
        let token = session["token"].as_str().expect("token").to_string();
        assert_eq!(token.len(), 48);

        let mut data = client(address, &format!("/data?token={token}")).await;
        assert_eq!(next_json(&mut data).await["t"], "attached");
        assert_eq!(next_json(&mut viewer).await["t"], "attached");

        send_bytes(&mut viewer, &[1, 2, 3, 4]).await;
        match timeout(Duration::from_secs(5), data.next())
            .await
            .expect("relay timed out")
            .expect("relay closed")
            .expect("relay error")
        {
            ClientMessage::Binary(bytes) => assert_eq!(&bytes[..], &[1, 2, 3, 4]),
            other => panic!("unexpected message: {other:?}"),
        }

        send_bytes(&mut data, &[9, 8, 7]).await;
        match timeout(Duration::from_secs(5), viewer.next())
            .await
            .expect("relay timed out")
            .expect("relay closed")
            .expect("relay error")
        {
            ClientMessage::Binary(bytes) => assert_eq!(&bytes[..], &[9, 8, 7]),
            other => panic!("unexpected message: {other:?}"),
        }

        let mut viewer2 = client(address, &format!("/connect?id={id}")).await;
        let session2 = next_json(&mut host).await;
        assert_eq!(session2["t"], "session");
        let token2 = session2["token"].as_str().expect("token").to_string();
        assert_ne!(token, token2);
        assert_eq!(token2.len(), 48);

        let mut data2 = client(address, &format!("/data?token={token2}")).await;
        assert_eq!(next_json(&mut data2).await["t"], "attached");
        assert_eq!(next_json(&mut viewer2).await["t"], "attached");

        send_bytes(&mut viewer2, &[5, 6, 7]).await;
        match timeout(Duration::from_secs(5), data2.next())
            .await
            .expect("relay timed out")
            .expect("relay closed")
            .expect("relay error")
        {
            ClientMessage::Binary(bytes) => assert_eq!(&bytes[..], &[5, 6, 7]),
            other => panic!("unexpected message: {other:?}"),
        }

        send_bytes(&mut data2, &[11, 12]).await;
        match timeout(Duration::from_secs(5), viewer2.next())
            .await
            .expect("relay timed out")
            .expect("relay closed")
            .expect("relay error")
        {
            ClientMessage::Binary(bytes) => assert_eq!(&bytes[..], &[11, 12]),
            other => panic!("unexpected message: {other:?}"),
        }

        let mut listing = client(address, "/devices").await;
        assert_eq!(
            next_json(&mut listing).await["devices"][0]["busy"],
            true
        );

        let mut bad = client(address, &format!("/data?token={}", "0".repeat(48))).await;
        assert_eq!(next_json(&mut bad).await["t"], "error");

        viewer.close(None).await.unwrap();

        let mut ended = false;
        for _ in 0..3 {
            match timeout(Duration::from_secs(2), data.next()).await {
                Ok(None) | Ok(Some(Ok(ClientMessage::Close(_)))) => {
                    ended = true;
                    break;
                }
                Ok(Some(Err(_))) | Err(_) => {
                    ended = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(ended, "host data channel stayed open after the viewer left");

        // Closing the first viewer must leave the second session working.
        send_bytes(&mut viewer2, &[13, 14]).await;
        match timeout(Duration::from_secs(5), data2.next())
            .await
            .expect("relay timed out")
            .expect("relay closed")
            .expect("relay error")
        {
            ClientMessage::Binary(bytes) => assert_eq!(&bytes[..], &[13, 14]),
            other => panic!("unexpected message: {other:?}"),
        }

        viewer2.close(None).await.unwrap();
        let mut ended = false;
        for _ in 0..3 {
            match timeout(Duration::from_secs(2), data2.next()).await {
                Ok(None) | Ok(Some(Ok(ClientMessage::Close(_)))) => {
                    ended = true;
                    break;
                }
                Ok(Some(Err(_))) | Err(_) => {
                    ended = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(ended, "second host data channel stayed open after the viewer left");

        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut probe = client(address, &format!("/presence?id={id}")).await;
        assert_eq!(next_json(&mut probe).await["online"], true);
        let mut listing = client(address, "/devices").await;
        assert_eq!(
            next_json(&mut listing).await["devices"][0]["busy"],
            false
        );
    }

    #[tokio::test]
    async fn host_refuses_a_fifth_concurrent_session() {
        let address = start_test_relay().await;
        let id = "123456789";
        let mut host = client(address, &format!("/host?id={id}")).await;
        assert_eq!(next_json(&mut host).await["t"], "ready");

        let mut viewers = Vec::new();
        for _ in 0..MAX_SESSIONS_PER_HOST {
            let viewer = client(address, &format!("/connect?id={id}")).await;
            assert_eq!(next_json(&mut host).await["t"], "session");
            viewers.push(viewer);
        }

        let mut fifth = client(address, &format!("/connect?id={id}")).await;
        let message = next_json(&mut fifth).await;
        assert_eq!(message["t"], "error");
        assert!(message["message"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase()
            .contains("maximum"));
    }

    #[tokio::test]
    async fn devices_lists_registered_hosts_with_metadata() {
        let address = start_test_relay().await;

        let mut empty = client(address, "/devices").await;
        let listing = next_json(&mut empty).await;
        assert_eq!(listing["t"], "devices");
        assert_eq!(listing["devices"].as_array().unwrap().len(), 0);

        let mut host = client(
            address,
            "/host?id=123456789&name=DESK%20TOP&version=0.1.20&addrs=192.168.1.50%3A47100,100.64.0.2%3A47100",
        )
        .await;
        assert_eq!(next_json(&mut host).await["t"], "ready");

        let mut listing_ws = client(address, "/devices").await;
        let listing = next_json(&mut listing_ws).await;
        assert_eq!(listing["devices"][0]["id"], "123456789");
        assert_eq!(listing["devices"][0]["name"], "DESK TOP");
        assert_eq!(listing["devices"][0]["version"], "0.1.20");
        assert_eq!(listing["devices"][0]["addrs"][0], "192.168.1.50:47100");
        assert_eq!(listing["devices"][0]["addrs"][1], "100.64.0.2:47100");
        assert_eq!(listing["devices"][0]["busy"], false);

        // A viewer keeps the host marked busy while at least one session is active.
        let viewer = client(address, "/connect?id=123456789").await;
        assert_eq!(next_json(&mut host).await["t"], "session");
        let mut busy = client(address, "/devices").await;
        assert_eq!(next_json(&mut busy).await["devices"][0]["busy"], true);
        drop(viewer);
    }
}
