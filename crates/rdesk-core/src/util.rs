use rand::RngCore;
use std::net::UdpSocket;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    rand::rngs::OsRng.fill_bytes(&mut out);
    out
}

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    let mut s = String::with_capacity(bytes * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub fn generate_id() -> String {
    let mut rng = rand::thread_rng();
    let first = (rng.next_u32() % 9) + 1;
    let rest = rng.next_u32() % 100_000_000;
    format!("{first}{rest:08}")
}

pub fn generate_password() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::thread_rng();
    let mut out = String::with_capacity(10);
    for _ in 0..10 {
        let idx = (rng.next_u32() as usize) % ALPHABET.len();
        out.push(ALPHABET[idx] as char);
    }
    out
}

pub fn normalize_id(raw: &str) -> Option<String> {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
        .collect();
    if compact.len() == 9 && compact.chars().all(|c| c.is_ascii_digit()) && !compact.starts_with('0') {
        Some(compact)
    } else {
        None
    }
}

pub fn hostname() -> String {
    #[cfg(windows)]
    {
        return std::env::var("COMPUTERNAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|s| sanitize_label(&s, 64))
            .unwrap_or_else(|| "Windows PC".to_string());
    }
    #[cfg(not(windows))]
    {
        let os_name = {
            #[cfg(target_os = "linux")]
            {
                let mut buf = [0u8; 256];
                let ok = unsafe {
                    libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) == 0
                };
                if ok {
                    buf[buf.len() - 1] = 0;
                    let end = buf.iter().position(|byte| *byte == 0).unwrap_or(buf.len());
                    std::str::from_utf8(&buf[..end])
                        .ok()
                        .map(|name| name.trim().to_string())
                        .filter(|name| !name.is_empty())
                } else {
                    None
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                None
            }
        };
        os_name
            .or_else(|| {
                std::env::var("HOSTNAME")
                    .or_else(|_| std::env::var("COMPUTERNAME"))
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .map(|s| sanitize_label(&s, 64))
            .unwrap_or_else(|| "rDesk device".to_string())
    }
}

pub fn sanitize_label(raw: &str, max: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect();
    if cleaned.trim().is_empty() {
        "Unknown".to_string()
    } else {
        cleaned.trim().to_string()
    }
}

pub fn local_ip() -> String {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return "127.0.0.1".to_string();
    };
    if sock.connect("8.8.8.8:80").is_err() {
        return "127.0.0.1".to_string();
    }
    sock.local_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string())
}

/// Non-loopback IPv4 addresses on this machine (LAN and VPN, including
/// Tailscale's 100.64/10 range). Hosts advertise these through the relay so a
/// viewer can try a direct path before falling back to the relay.
pub fn local_addresses() -> Vec<String> {
    let mut addresses: Vec<(u8, String)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            std::net::IpAddr::V4(ip)
                if !ip.is_loopback() && !ip.is_link_local() && !ip.is_unspecified() =>
            {
                let octets = ip.octets();
                // Tailscale uses 100.64/10. Prefer it, then private LANs.
                let rank = if octets[0] == 100 && (64..=127).contains(&octets[1]) {
                    0
                } else if ip.is_private() {
                    1
                } else {
                    2
                };
                Some((rank, ip.to_string()))
            }
            _ => None,
        })
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses.truncate(6);
    addresses.into_iter().map(|(_, ip)| ip).collect()
}

pub fn sanitize_target(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() || value.len() > 255 {
        return None;
    }
    if value.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_normalized_and_formatted() {
        assert_eq!(normalize_id("123 456 789").as_deref(), Some("123456789"));
        assert_eq!(normalize_id("123-456-789").as_deref(), Some("123456789"));
        assert_eq!(normalize_id("023456789"), None);
        assert_eq!(normalize_id("12345678"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hostname_is_not_the_placeholder_on_linux() {
        assert_ne!(hostname(), "rDesk device");
    }

    #[test]
    fn generated_ids_are_valid() {
        for _ in 0..50 {
            let id = generate_id();
            assert_eq!(normalize_id(&id).as_deref(), Some(id.as_str()));
        }
    }
}
