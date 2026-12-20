//! Optional relay transport for internet sessions.
//!
//! The relay never terminates the rDesk protocol: it forwards an already
//! encrypted byte stream between a host and a viewer. The host keeps an
//! outbound control connection to the relay, so no inbound port or NAT
//! traversal is required.
//!
//! Wire protocol (all control frames are JSON text, all session bytes are
//! binary WebSocket messages):
//!
//! ```text
//! host     --- GET /host?id=<9 digits> -----------> ready
//! viewer   --- GET /presence?id=<9 digits> -------> presence { online }
//! viewer   --- GET /connect?id=<9 digits> --------> (waits)
//! relay    --- { "t": "session", "token": .. } ---> host control
//! host     --- GET /data?token=<token> -----------> attached  (spliced)
//! viewer   --------------------------------------> attached  (spliced)
//! ```
//!
//! A session token is single use and short lived. Both ends still exchange the
//! normal rDesk intro and handshake inside the tunnel, so the relay only
//! ever sees ciphertext.
//!
//! This module lives in the core so both the portable host and the Windows
//! service register with the relay.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

use crate::io::BoxedIo;
use crate::util;

const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
const PAIR_TIMEOUT: Duration = Duration::from_secs(30);
const RELAY_BUFFER: usize = 64 * 1024;
const RECONNECT_MAX: u64 = 30;
/// How often the host pings the relay while its registration is idle. This both
/// keeps NAT/firewall mappings alive and gives us a liveness signal.
#[cfg(not(test))]
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(20);
#[cfg(test)]
const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(200);
/// Reconnect when the relay has not sent anything (including a pong) for this
/// long. Without this, a half-open socket after a sleep/network change would
/// leave the host silently unregistered until the service was restarted.
#[cfg(not(test))]
const KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(75);
#[cfg(test)]
const KEEPALIVE_TIMEOUT: Duration = Duration::from_millis(800);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A relayed byte stream. It behaves like a TCP connection for the protocol
/// layer; the underlying transport is a WebSocket to the relay server.
pub type RelayStream = DuplexStream;

/// Status and diagnostics sink for the host side of the relay connection.
pub trait RelayHostEvents: Send + Sync {
    /// Whether this device is currently registered with the relay.
    fn online(&self, online: bool);
    /// A human-readable event for the local log.
    fn log(&self, message: String);
    /// A failure worth surfacing to the user (once per outage).
    fn error(&self, message: String);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayConfig {
    /// Normalized base URL, for example `wss://relay.example.com`.
    pub url: String,
    pub secret: String,
}

impl RelayConfig {
    /// Build a relay config from user settings. Returns `None` when relay use is
    /// disabled or the URL is not valid.
    pub fn from_settings(url: &str, secret: &str) -> Option<Self> {
        let url = normalize_base(url).ok()?;
        Some(Self {
            url,
            secret: secret.trim().to_string(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayCheck {
    /// Whether the supplied device ID is currently registered with the relay.
    pub online: bool,
    /// Round-trip time for the WebSocket handshake and the presence reply.
    pub latency_ms: u64,
}

/// One host currently registered with the relay, as reported by `/devices`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayDevice {
    pub id: String,
    /// Friendly machine name reported at registration. Empty for hosts that
    /// registered before metadata was added.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// Direct addresses advertised by the host (`ip:port`), so a viewer can
    /// try LAN or VPN before using the relay.
    #[serde(default)]
    pub addrs: Vec<String>,
    /// The relay is holding a viewer pairing for this host.
    #[serde(default)]
    pub busy: bool,
}

/// Accept `https://`, `http://`, `wss://`, `ws://`, or a bare host and return a
/// canonical WebSocket base URL without a trailing slash.
pub fn normalize_base(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a relay server address".to_string());
    }

    let (scheme, rest) = match trimmed.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("wss".to_string(), trimmed),
    };
    let scheme = match scheme.as_str() {
        "wss" => "wss",
        "ws" => "ws",
        "https" => "wss",
        "http" => "ws",
        other => {
            return Err(format!(
                "The relay server must use ws:// or wss://, not {other}://"
            ))
        }
    };

    let rest = rest.trim_end_matches('/');
    if rest.is_empty() {
        return Err("Enter a relay server address".to_string());
    }
    if rest.contains('?') || rest.contains('#') {
        return Err("The relay server address cannot contain a query or fragment".to_string());
    }
    if rest.chars().any(char::is_whitespace) {
        return Err("The relay server address cannot contain spaces".to_string());
    }

    Ok(format!("{scheme}://{rest}"))
}

fn endpoint(base: &str, path: &str, params: &[(&str, &str)]) -> String {
    let mut url = format!("{base}{path}");
    for (index, (key, value)) in params.iter().enumerate() {
        url.push(if index == 0 { '?' } else { '&' });
        url.push_str(key);
        url.push('=');
        url.push_str(&encode_query(value));
    }
    url
}

/// Percent-encode a query value. Host names can contain spaces and other
/// characters that are not valid in a URL.
fn encode_query(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

#[derive(Debug, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Control {
    Ready,
    Attached,
    Session { token: String },
    Presence { online: bool },
    Devices { devices: Vec<RelayDevice> },
    Error { #[serde(default)] message: String },
    #[serde(other)]
    Unknown,
}

fn parse_control(text: &str) -> Control {
    serde_json::from_str(text).unwrap_or(Control::Unknown)
}

/// Ask the relay whether a device is currently registered.
pub async fn probe(cfg: &RelayConfig, id: &str) -> Result<(), String> {
    let mut ws = dial(cfg, "/presence", &[("id", id)]).await?;
    match wait_control(&mut ws, CONTROL_TIMEOUT).await? {
        Control::Presence { online: true } => Ok(()),
        Control::Presence { online: false } => Err(
            "The device is not connected to the relay. Check that rDesk is running and hosting there."
                .to_string(),
        ),
        Control::Error { message } => Err(if message.is_empty() {
            "The relay rejected the request".to_string()
        } else {
            message
        }),
        _ => Err("The relay server sent an unexpected response".to_string()),
    }
}

/// List the hosts currently registered with the relay. Requires the same
/// secret as the other endpoints; the relay has no accounts, so every device
/// holding the secret can see the list.
pub async fn list_devices(cfg: &RelayConfig) -> Result<Vec<RelayDevice>, String> {
    let mut ws = dial(cfg, "/devices", &[]).await?;
    match wait_control(&mut ws, CONTROL_TIMEOUT).await? {
        Control::Devices { devices } => Ok(devices),
        Control::Error { message } => Err(if message.is_empty() {
            "The relay rejected the request".to_string()
        } else {
            message
        }),
        _ => Err("The relay server sent an unexpected response".to_string()),
    }
}

/// Verify that the relay answers and accepts our secret. Unlike [`probe`], this
/// succeeds even when the device ID is offline, so Settings can confirm the
/// server before hosting starts.
pub async fn check(cfg: &RelayConfig, id: &str) -> Result<RelayCheck, String> {
    let started = std::time::Instant::now();
    let mut ws = dial(cfg, "/presence", &[("id", id)]).await?;
    let control = wait_control(&mut ws, CONTROL_TIMEOUT).await?;
    let latency_ms = started.elapsed().as_millis() as u64;

    match control {
        Control::Presence { online } => Ok(RelayCheck { online, latency_ms }),
        Control::Error { message } => Err(if message.is_empty() {
            "The relay rejected the check".to_string()
        } else {
            message
        }),
        _ => Err("The relay server sent an unexpected response".to_string()),
    }
}

/// Open an encrypted-tunnel byte stream to a host through the relay.
pub async fn connect(cfg: &RelayConfig, id: &str) -> Result<RelayStream, String> {
    let mut ws = dial(cfg, "/connect", &[("id", id)]).await?;
    match wait_control(&mut ws, PAIR_TIMEOUT).await? {
        Control::Attached => Ok(spawn_bridge(ws)),
        Control::Error { message } => Err(if message.is_empty() {
            "The relay could not reach that device".to_string()
        } else {
            message
        }),
        _ => Err("The relay server sent an unexpected response".to_string()),
    }
}

/// Opens a short-lived host registration with the relay using the supplied
/// settings, then disconnects. This proves the address and secret are accepted
/// before the user saves the configuration.
pub async fn test_registration(
    cfg: &RelayConfig,
    id: &str,
    port: u16,
) -> Result<RelayCheck, String> {
    struct ProbeEvents {
        online: Arc<tokio::sync::Notify>,
    }

    impl RelayHostEvents for ProbeEvents {
        fn online(&self, online: bool) {
            if online {
                // notify_one keeps a permit if registration finishes before the
                // caller starts waiting.
                self.online.notify_one();
            }
        }
        fn log(&self, _message: String) {}
        fn error(&self, _message: String) {}
    }

    let started = std::time::Instant::now();
    let cancel = CancellationToken::new();
    let (sessions_tx, mut sessions_rx) =
        mpsc::channel::<(BoxedIo, String)>(1);
    // Discard any session the relay tries to attach during the probe.
    tokio::spawn(async move { while sessions_rx.recv().await.is_some() {} });
    let notify = Arc::new(tokio::sync::Notify::new());
    let events = Arc::new(ProbeEvents {
        online: notify.clone(),
    });
    let task = tokio::spawn(host_loop(
        cfg.clone(),
        id.to_string(),
        util::hostname(),
        crate::APP_VERSION.to_string(),
        port,
        sessions_tx,
        cancel.clone(),
        events,
    ));
    let result = tokio::time::timeout(Duration::from_secs(6), notify.notified()).await;
    cancel.cancel();
    task.abort();
    match result {
        Ok(()) => Ok(RelayCheck {
            online: false,
            latency_ms: started.elapsed().as_millis() as u64,
        }),
        Err(_) => Err(
            "The relay did not accept the device registration. Check the address, secret, and relay policy."
                .to_string(),
        ),
    }
}
/// Maintain the host's outbound control connection and push one byte stream per
/// attached viewer into `sessions` as `(stream, "relay")`.
///
/// `name` and `version` are stored by the relay and shown in the viewer's
/// relay device list.
pub async fn host_loop(
    cfg: RelayConfig,
    id: String,
    name: String,
    version: String,
    port: u16,
    sessions: mpsc::Sender<(BoxedIo, String)>,
    cancel: CancellationToken,
    events: Arc<dyn RelayHostEvents>,
) {
    let addrs = util::local_addresses()
        .iter()
        .map(|ip| format!("{ip}:{port}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut backoff = 1u64;
    let mut reported = false;

    loop {
        if cancel.is_cancelled() {
            break;
        }

        let result = host_connection(
            &cfg,
            &id,
            &name,
            &version,
            &addrs,
            &sessions,
            &cancel,
            &mut backoff,
            &events,
        )
        .await;
        events.online(false);

        if cancel.is_cancelled() {
            break;
        }

        if let Err(err) = result {
            if !reported {
                reported = true;
                events.error(format!("Relay: {err}"));
            }
        }

        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
        }
        backoff = (backoff * 2).min(RECONNECT_MAX);
    }

    events.online(false);
}

async fn host_connection(
    cfg: &RelayConfig,
    id: &str,
    name: &str,
    version: &str,
    addrs: &str,
    sessions: &mpsc::Sender<(BoxedIo, String)>,
    cancel: &CancellationToken,
    backoff: &mut u64,
    events: &Arc<dyn RelayHostEvents>,
) -> Result<(), String> {
    let mut ws = dial(
        cfg,
        "/host",
        &[
            ("id", id),
            ("name", name),
            ("version", version),
            ("addrs", addrs),
        ],
    )
    .await?;
    match wait_control(&mut ws, CONTROL_TIMEOUT).await? {
        Control::Ready => {}
        Control::Error { message } => {
            return Err(if message.is_empty() {
                "The relay refused the registration".to_string()
            } else {
                message
            })
        }
        _ => return Err("The relay server sent an unexpected response".to_string()),
    }

    *backoff = 1;
    events.log(format!("relay registered: {} id={id}", cfg.url));
    events.online(true);

    let (mut sink, mut stream) = ws.split();
    let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keepalive.tick().await;
    let mut last_seen = tokio::time::Instant::now();

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = sink.close().await;
                return Ok(());
            }
            _ = keepalive.tick() => {
                if last_seen.elapsed() >= KEEPALIVE_TIMEOUT {
                    return Err(format!(
                        "The relay stopped responding for {} seconds",
                        KEEPALIVE_TIMEOUT.as_secs()
                    ));
                }
                let sent = tokio::time::timeout(
                    Duration::from_secs(10),
                    sink.send(Message::Ping(Vec::new().into())),
                )
                .await;
                if !matches!(sent, Ok(Ok(()))) {
                    return Err("The relay connection closed".to_string());
                }
            }
            message = stream.next() => {
                last_seen = tokio::time::Instant::now();
                match message {
                    Some(Ok(Message::Text(text))) => match parse_control(&text) {
                        Control::Session { token } => {
                            match open_data(cfg, &token).await {
                                Ok(io) => {
                                    if sessions.send((Box::new(io), "relay".to_string())).await.is_err() {
                                        return Ok(());
                                    }
                                }
                                Err(err) => {
                                    events.error(format!("Relay: could not open the session: {err}"));
                                }
                            }
                        }
                        Control::Error { message } => {
                            return Err(if message.is_empty() {
                                "The relay closed the registration".to_string()
                            } else {
                                message
                            })
                        }
                        _ => {}
                    },
                    Some(Ok(Message::Ping(payload))) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            return Ok(());
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Err(err)) => return Err(format!("relay connection failed: {err}")),
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

async fn open_data(cfg: &RelayConfig, token: &str) -> Result<RelayStream, String> {
    let mut ws = dial(cfg, "/data", &[("token", token)]).await?;
    match wait_control(&mut ws, DIAL_TIMEOUT).await? {
        Control::Attached => Ok(spawn_bridge(ws)),
        Control::Error { message } => Err(if message.is_empty() {
            "The relay rejected the session".to_string()
        } else {
            message
        }),
        _ => Err("The relay server sent an unexpected response".to_string()),
    }
}

async fn dial(cfg: &RelayConfig, path: &str, params: &[(&str, &str)]) -> Result<Ws, String> {
    let url = endpoint(&cfg.url, path, params);
    let mut request = url
        .clone()
        .into_client_request()
        .map_err(|e| format!("Invalid relay address {url}: {e}"))?;

    if !cfg.secret.is_empty() {
        let header = HeaderValue::from_str(&format!("Bearer {}", cfg.secret))
            .map_err(|_| "The relay secret contains invalid characters".to_string())?;
        request.headers_mut().insert(AUTHORIZATION, header);
    }

    let result = tokio::time::timeout(DIAL_TIMEOUT, connect_async(request))
        .await
        .map_err(|_| format!("The relay server did not answer within {} seconds", DIAL_TIMEOUT.as_secs()))?
        .map_err(|err| match err {
            WsError::Http(response) if matches!(response.status().as_u16(), 401 | 403) => {
                "The relay rejected the connection. Check the relay secret.".to_string()
            }
            other => format!("Could not connect to the relay server: {other}"),
        })?;

    Ok(result.0)
}

async fn wait_control(ws: &mut Ws, limit: Duration) -> Result<Control, String> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Err(_) => return Err("The relay server did not answer in time".to_string()),
            Ok(None) => return Err("The relay server closed the connection".to_string()),
            Ok(Some(Err(err))) => return Err(format!("The relay connection failed: {err}")),
            Ok(Some(Ok(Message::Text(text)))) => return Ok(parse_control(&text)),
            Ok(Some(Ok(Message::Close(_)))) => {
                return Err("The relay server closed the connection".to_string())
            }
            Ok(Some(Ok(Message::Ping(payload)))) => {
                ws.send(Message::Pong(payload))
                    .await
                    .map_err(|e| format!("The relay connection failed: {e}"))?;
            }
            Ok(Some(Ok(_))) => {}
        }
    }
}

/// Bridge one WebSocket data channel to a local byte stream.
fn spawn_bridge(ws: Ws) -> RelayStream {
    let (mut sink, mut stream) = ws.split();
    let (app_side, relay_side) = tokio::io::duplex(RELAY_BUFFER);
    let (mut relay_read, mut relay_write) = tokio::io::split(relay_side);

    tokio::spawn(async move {
        let mut buffer = vec![0u8; RELAY_BUFFER];

        loop {
            tokio::select! {
                message = stream.next() => {
                    match message {
                        Some(Ok(Message::Binary(data))) => {
                            if relay_write.write_all(&data).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Text(text))) => {
                            if let Control::Error { .. } = parse_control(&text) {
                                break;
                            }
                        }
                        Some(Ok(Message::Ping(payload))) => {
                            if sink.send(Message::Pong(payload)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Err(_)) => break,
                        Some(Ok(_)) => {}
                    }
                }
                read = relay_read.read(&mut buffer) => {
                    match read {
                        Ok(0) => break,
                        Ok(count) => {
                            let payload = buffer[..count].to_vec();
                            if sink.send(Message::Binary(payload.into())).await.is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
        }

        let _ = sink.close().await;
    });

    app_side
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;

    #[derive(Default)]
    struct TestEvents {
        registrations: AtomicUsize,
    }

    impl RelayHostEvents for TestEvents {
        fn online(&self, online: bool) {
            if online {
                self.registrations.fetch_add(1, Ordering::SeqCst);
            }
        }
        fn log(&self, _message: String) {}
        fn error(&self, _message: String) {}
    }

    #[tokio::test]
    async fn host_reconnects_when_the_relay_goes_silent() {
        // A relay that registers the host and then stops answering: the socket
        // stays open, but nothing is read or sent. That is what a half-open
        // connection after a sleep or NAT timeout looks like.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut ws = accept_async(stream).await.unwrap();
                    let ready = r#"{"t":"ready"}"#;
                    if ws.send(Message::text(ready)).await.is_ok() {
                        std::future::pending::<()>().await;
                    }
                });
            }
        });

        let cfg = RelayConfig {
            url: format!("ws://{address}"),
            secret: String::new(),
        };
        let (sessions, _session_rx) = mpsc::channel(4);
        let cancel = CancellationToken::new();
        let events = Arc::new(TestEvents::default());

        let handle = tokio::spawn(host_loop(
            cfg,
            "123456789".to_string(),
            "Test PC".to_string(),
            "0.0.0".to_string(),
            47100,
            sessions,
            cancel.clone(),
            events.clone(),
        ));

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while events.registrations.load(Ordering::SeqCst) < 2 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the host did not re-register after the relay went silent"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        cancel.cancel();
        let _ = handle.await;
    }

    #[test]
    fn relay_urls_are_normalized() {
        assert_eq!(
            normalize_base("https://relay.example.com/").unwrap(),
            "wss://relay.example.com"
        );
        assert_eq!(
            normalize_base("relay.example.com").unwrap(),
            "wss://relay.example.com"
        );
        assert_eq!(
            normalize_base("http://127.0.0.1:8790").unwrap(),
            "ws://127.0.0.1:8790"
        );
        assert_eq!(
            normalize_base("wss://example.com/relay/").unwrap(),
            "wss://example.com/relay"
        );
    }

    #[test]
    fn relay_urls_are_rejected() {
        assert!(normalize_base("").is_err());
        assert!(normalize_base("ftp://example.com").is_err());
        assert!(normalize_base("wss://example.com?x=1").is_err());
        assert!(normalize_base("wss://").is_err());
    }

    #[test]
    fn endpoints_carry_the_lookup_value() {
        assert_eq!(
            endpoint("wss://relay.example.com", "/host", &[("id", "123456789")]),
            "wss://relay.example.com/host?id=123456789"
        );
        assert_eq!(
            endpoint(
                "wss://relay.example.com",
                "/host",
                &[("id", "123456789"), ("name", "DESK TOP"), ("version", "0.1.20")]
            ),
            "wss://relay.example.com/host?id=123456789&name=DESK%20TOP&version=0.1.20"
        );
    }

    #[test]
    fn control_messages_parse() {
        assert!(matches!(parse_control(r#"{"t":"ready"}"#), Control::Ready));
        assert!(matches!(
            parse_control(r#"{"t":"session","token":"abc"}"#),
            Control::Session { .. }
        ));
        assert!(matches!(
            parse_control(r#"{"t":"presence","online":true}"#),
            Control::Presence { online: true }
        ));
        match parse_control(
            r#"{"t":"devices","devices":[{"id":"123456789","name":"FALCON","version":"0.1.20","busy":true}]}"#,
        ) {
            Control::Devices { devices } => {
                assert_eq!(devices.len(), 1);
                assert_eq!(devices[0].name, "FALCON");
                assert!(devices[0].busy);
            }
            _ => panic!("devices did not parse"),
        }
        assert!(matches!(
            parse_control(r#"{"t":"nope"}"#),
            Control::Unknown
        ));
    }
}
