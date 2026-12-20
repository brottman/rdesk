//! Keeps the Windows Firewall rules in sync with the configured host ports.
//!
//! The installer adds rules for the default ports, but the service config can
//! import or use a different host/discovery port. Reconcile the rules at every
//! start so direct LAN connections reach the actual listener instead of being
//! blocked on the default port only.

use std::process::Command;

use crate::log;

/// Replace the two named inbound rules with ones for the configured ports.
/// Failures are logged and do not stop the service; the relay path still works
/// without an inbound rule.
pub fn ensure(host_port: u16, discovery_port: u16) {
    for (name, protocol, port) in [
        ("rDesk Host (TCP)", "TCP", host_port),
        ("rDesk Host (UDP)", "UDP", discovery_port),
    ] {
        // Older installs and repeated starts can leave duplicates; netsh may
        // remove only one per call, so clear a few before adding the current one.
        for _ in 0..3 {
            let _ = Command::new("netsh")
                .args([
                    "advfirewall",
                    "firewall",
                    "delete",
                    "rule",
                    &format!("name={name}"),
                ])
                .output();
        }

        let result = Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "add",
                "rule",
                &format!("name={name}"),
                "dir=in",
                "action=allow",
                &format!("protocol={protocol}"),
                &format!("localport={port}"),
                "profile=any",
            ])
            .output();

        match result {
            Ok(output) if output.status.success() => {
                log::write(format!(
                    "firewall: {name} allows {protocol} {port} on all profiles"
                ));
            }
            Ok(output) => {
                log::write(format!(
                    "firewall: could not add {name} for {protocol} {port}: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            Err(err) => {
                log::write(format!(
                    "firewall: could not run netsh for {name} ({protocol} {port}): {err}"
                ));
            }
        }
    }
}
