use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use tokio::net::UdpSocket;
use tokio::time::{sleep, timeout, Duration};
use tokio_util::sync::CancellationToken;

use crate::util;

// Frozen pre-rename wire constant. Keep it stable so earlier builds are still
// discovered; it is a protocol marker, not branding.
const MAGIC: &str = "ROTTMANDESK_DISCOVERY_V1";
const ANNOUNCE_INTERVAL: Duration = Duration::from_millis(1400);

#[derive(Debug, Clone)]
pub struct AnnouncementConfig {
    pub id: String,
    pub hostname: String,
    pub port: u16,
    pub discovery_port: u16,
}

#[derive(Debug, Serialize, Deserialize)]
struct Packet {
    magic: String,
    version: u16,
    id: String,
    hostname: String,
    port: u16,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub id: String,
    pub hostname: String,
    pub ip: String,
    pub port: u16,
    pub version: String,
}

pub async fn announce_loop(cfg: AnnouncementConfig, cancel: CancellationToken) -> Result<(), String> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|e| format!("Could not open the discovery socket: {e}"))?;
    socket
        .set_broadcast(true)
        .map_err(|e| format!("Could not enable UDP broadcast: {e}"))?;

    let packet = serde_json::to_vec(&Packet {
        magic: MAGIC.to_string(),
        version: 1,
        id: cfg.id.clone(),
        hostname: cfg.hostname.clone(),
        port: cfg.port,
    })
    .map_err(|e| format!("Could not encode the discovery packet: {e}"))?;

    loop {
        // Broadcast for other machines, and loopback for a second instance on this one.
        let _ = socket
            .send_to(&packet, ("255.255.255.255", cfg.discovery_port))
            .await;
        let _ = socket
            .send_to(&packet, ("127.0.0.1", cfg.discovery_port))
            .await;

        tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            _ = sleep(ANNOUNCE_INTERVAL) => {}
        }
    }
}

pub async fn discover(
    timeout_ms: u64,
    discovery_port: u16,
    exclude_id: Option<&str>,
) -> Result<Vec<Peer>, String> {
    let wait = Duration::from_millis(timeout_ms.clamp(500, 5000));
    let socket = UdpSocket::bind(("0.0.0.0", discovery_port))
        .await
        .map_err(|e| {
            format!(
                "Could not listen for nearby devices on UDP {discovery_port}: {e}. Another discovery scan may already be running."
            )
        })?;
    let _ = socket.set_broadcast(true);

    let deadline = tokio::time::Instant::now() + wait;
    let mut peers: HashMap<String, Peer> = HashMap::new();
    let mut buf = [0u8; 2048];

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match timeout(remaining, socket.recv_from(&mut buf)).await {
            Ok(Ok((len, addr))) => {
                if let Some(peer) = parse_packet(&buf[..len], addr) {
                    if exclude_id == Some(peer.id.as_str()) {
                        continue;
                    }
                    peers.insert(peer.id.clone(), peer);
                }
            }
            Ok(Err(err)) => return Err(format!("Discovery receive failed: {err}")),
            Err(_) => break,
        }
    }

    let mut out: Vec<Peer> = peers.into_values().collect();
    out.sort_by(|a, b| {
        a.hostname
            .to_lowercase()
            .cmp(&b.hostname.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

fn parse_packet(buf: &[u8], addr: SocketAddr) -> Option<Peer> {
    let packet: Packet = serde_json::from_slice(buf).ok()?;
    if packet.magic != MAGIC || packet.version != 1 {
        return None;
    }
    let id = util::normalize_id(&packet.id)?;
    if packet.port < 1024 {
        return None;
    }
    Some(Peer {
        id,
        hostname: util::sanitize_label(&packet.hostname, 64),
        ip: addr.ip().to_string(),
        port: packet.port,
        version: crate::config::APP_VERSION.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_packets_are_parsed() {
        let packet = serde_json::to_vec(&Packet {
            magic: MAGIC.to_string(),
            version: 1,
            id: "123456789".to_string(),
            hostname: "Test PC".to_string(),
            port: 47100,
        })
        .unwrap();
        let addr: SocketAddr = "192.168.1.5:47101".parse().unwrap();
        let peer = parse_packet(&packet, addr).unwrap();
        assert_eq!(peer.id, "123456789");
        assert_eq!(peer.ip, "192.168.1.5");
        assert_eq!(peer.port, 47100);
    }

    #[test]
    fn invalid_packets_are_rejected() {
        let addr: SocketAddr = "192.168.1.5:47101".parse().unwrap();
        assert!(parse_packet(b"not json", addr).is_none());
        let packet = serde_json::to_vec(&Packet {
            magic: MAGIC.to_string(),
            version: 1,
            id: "000000000".to_string(),
            hostname: "Test PC".to_string(),
            port: 47100,
        })
        .unwrap();
        assert!(parse_packet(&packet, addr).is_none());
    }
}
