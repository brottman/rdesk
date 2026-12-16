//! Wake-on-LAN magic packets and local ARP lookup.
//!
//! A sleeping host cannot answer discovery, so the viewer sends a Layer-2 magic
//! packet to the host's MAC address on every broadcast network this machine is
//! attached to, then retries the normal contact flow until the host wakes.

use std::net::{Ipv4Addr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use if_addrs::IfAddr;

pub const WOL_PORTS: [u16; 2] = [9, 7];

/// Parses `AA:BB:CC:DD:EE:FF`, `AA-BB-CC-DD-EE-FF`, or plain hex into bytes.
pub fn parse_mac(input: &str) -> Result<[u8; 6], String> {
    let cleaned: String = input
        .trim()
        .chars()
        .filter(|character| !matches!(character, ':' | '-' | '.' | ' ' | '\t'))
        .collect();
    if cleaned.len() != 12
        || !cleaned
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return Err("Enter a MAC address like AA:BB:CC:DD:EE:FF.".to_string());
    }
    let mut mac = [0u8; 6];
    for (index, byte) in mac.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&cleaned[index * 2..index * 2 + 2], 16)
            .map_err(|_| "Enter a MAC address like AA:BB:CC:DD:EE:FF.".to_string())?;
    }
    Ok(mac)
}

pub fn format_mac(mac: [u8; 6]) -> String {
    mac.iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Returns the 102-byte Wake-on-LAN magic packet: six `0xFF` bytes followed by
/// sixteen repetitions of the target MAC.
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut packet = [0u8; 102];
    packet[..6].fill(0xFF);
    for repetition in 0..16 {
        let start = 6 + repetition * 6;
        packet[start..start + 6].copy_from_slice(&mac);
    }
    packet
}

/// Every broadcast address worth trying: the limited broadcast, interface
/// directed broadcasts, and a host-mask /24 as a fallback for interfaces whose
/// netmask is unavailable.
pub fn broadcast_targets() -> Vec<Ipv4Addr> {
    let mut targets = vec![Ipv4Addr::BROADCAST];
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            let IfAddr::V4(v4) = interface.addr else {
                continue;
            };
            if v4.ip.is_loopback() || v4.ip.is_link_local() || v4.ip.is_unspecified() {
                continue;
            }
            if let Some(broadcast) = v4.broadcast {
                targets.push(broadcast);
            } else {
                let ip = u32::from(v4.ip);
                let mask = u32::from(v4.netmask);
                if mask != 0 {
                    targets.push(Ipv4Addr::from(ip | !mask));
                }
                targets.push(Ipv4Addr::from(ip | 0xFF));
            }
        }
    }
    targets.sort();
    targets.dedup();
    targets
}

/// Sends the magic packet to every broadcast target on ports 9 and 7. Returns
/// an error only if no packet could be sent at all.
pub fn send_magic_packet(mac: &str) -> Result<(), String> {
    let parsed = parse_mac(mac)?;
    let packet = magic_packet(parsed);
    let socket = UdpSocket::bind(("0.0.0.0", 0))
        .map_err(|err| format!("Could not open a Wake-on-LAN socket: {err}"))?;
    socket
        .set_broadcast(true)
        .map_err(|err| format!("Could not enable Wake-on-LAN broadcast: {err}"))?;

    let mut sent = 0usize;
    let mut last_error = None;
    for target in broadcast_targets() {
        for port in WOL_PORTS {
            for _ in 0..2 {
                match socket.send_to(&packet, (target, port)) {
                    Ok(bytes) if bytes == packet.len() => sent += 1,
                    Ok(_) => {}
                    Err(err) => last_error = Some(err),
                }
            }
        }
    }
    if sent == 0 {
        return Err(format!(
            "Could not send the Wake-on-LAN packet: {}",
            last_error
                .map(|err| err.to_string())
                .unwrap_or_else(|| "no usable network interface".to_string())
        ));
    }
    Ok(())
}

/// Looks up an IPv4 neighbor's MAC in the local ARP table. This is best-effort:
/// Windows uses `arp -a`, Linux/Android read `/proc/net/arp` and fall back to
/// `ip neigh`.
pub fn lookup_mac(host: &str) -> Option<String> {
    if host.trim().to_ascii_lowercase().starts_with("relay:") {
        return None;
    }
    let ip = resolve_ipv4(host)?;
    if cfg!(windows) {
        let output = std::process::Command::new("arp")
            .args(["-a", &ip.to_string()])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        return find_mac_in(&text, &ip.to_string());
    }

    if let Ok(contents) = std::fs::read_to_string("/proc/net/arp") {
        if let Some(mac) = find_proc_arp_mac(&contents, &ip.to_string()) {
            return Some(mac);
        }
    }
    let output = std::process::Command::new("ip")
        .args(["neigh", "show", &ip.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    find_mac_in(&text, &ip.to_string())
}

fn resolve_ipv4(host: &str) -> Option<Ipv4Addr> {
    let trimmed = host.trim().trim_matches(['[', ']']);
    if let Ok(ip) = trimmed.parse::<Ipv4Addr>() {
        return Some(ip);
    }
    // Strip an optional `:port` suffix from `host:port` / `relay:...`.
    let host_only = trimmed
        .rsplit_once(':')
        .filter(|(_, port)| port.parse::<u16>().is_ok())
        .map(|(host, _)| host)
        .unwrap_or(trimmed);
    if let Ok(ip) = host_only.parse::<Ipv4Addr>() {
        return Some(ip);
    }
    host_only
        .to_socket_addrs()
        .ok()?
        .find_map(|addr| match addr.ip() {
            std::net::IpAddr::V4(ip) => Some(ip),
            std::net::IpAddr::V6(_) => None,
        })
}

fn find_proc_arp_mac(contents: &str, ip: &str) -> Option<String> {
    for line in contents.lines().skip(1) {
        let columns: Vec<&str> = line.split_whitespace().collect();
        if columns.len() < 4 || columns[0] != ip {
            continue;
        }
        let flags = u32::from_str_radix(columns[2].trim_start_matches("0x"), 16).ok()?;
        if flags & 0x2 == 0 {
            continue;
        }
        if let Ok(mac) = parse_mac(columns[3]) {
            return Some(format_mac(mac));
        }
    }
    None
}

fn find_mac_in(text: &str, ip: &str) -> Option<String> {
    for line in text.lines() {
        if !line.split_whitespace().any(|token| token == ip) {
            continue;
        }
        for token in line.split_whitespace() {
            let candidate = token.trim_matches(['(', ')', ',', ';']);
            if candidate.len() == 17
                && candidate
                    .chars()
                    .any(|character| matches!(character, ':' | '-'))
            {
                if let Ok(mac) = parse_mac(candidate) {
                    return Some(format_mac(mac));
                }
            }
        }
    }
    None
}

/// Poll interval used by callers waiting for a host to wake.
pub const WAKE_POLL_INTERVAL: Duration = Duration::from_millis(2000);
/// How long a viewer waits for the host after sending a magic packet.
pub const WAKE_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_mac_formats() {
        let expected = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
        assert_eq!(parse_mac("AA:BB:CC:DD:EE:FF").unwrap(), expected);
        assert_eq!(parse_mac("aa-bb-cc-dd-ee-ff").unwrap(), expected);
        assert_eq!(parse_mac("aabb.ccdd.eeff").unwrap(), expected);
        assert_eq!(format_mac(expected), "AA:BB:CC:DD:EE:FF");
        assert!(parse_mac("not a mac").is_err());
        assert!(parse_mac("AA:BB:CC").is_err());
    }

    #[test]
    fn magic_packet_has_the_standard_layout() {
        let mac = [1, 2, 3, 4, 5, 6];
        let packet = magic_packet(mac);
        assert_eq!(packet.len(), 102);
        assert!(packet[..6].iter().all(|byte| *byte == 0xFF));
        for repetition in 0..16 {
            let start = 6 + repetition * 6;
            assert_eq!(&packet[start..start + 6], &mac);
        }
    }

    #[test]
    fn proc_arp_and_command_output_are_parsed() {
        let proc_arp = "\
IP address       HW type     Flags       HW address            Mask     Device
192.168.1.20     0x1         0x2         aa:bb:cc:dd:ee:20     *        eno1
192.168.1.21     0x1         0x0         aa:bb:cc:dd:ee:21     *        eno1
";
        assert_eq!(
            find_proc_arp_mac(proc_arp, "192.168.1.20").as_deref(),
            Some("AA:BB:CC:DD:EE:20")
        );
        assert!(find_proc_arp_mac(proc_arp, "192.168.1.21").is_none());
        let windows = "  192.168.1.20          aa-bb-cc-dd-ee-20     dynamic";
        assert_eq!(
            find_mac_in(windows, "192.168.1.20").as_deref(),
            Some("AA:BB:CC:DD:EE:20")
        );
    }
}
