//! Tauri-free core shared by the desktop app, the service, and the session agent.
//!
//! Everything here compiles without the Tauri runtime: the wire protocol, the
//! crypto and record framing, monitor capture, display-mode selection, Win32
//! input injection, the host session engine, and the status/approval boundary
//! the service implements over its IPC pipe.

/// Application version, shared by the desktop, service, and agent through the
/// workspace version.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Relay server URL compiled into this build with `RDESK_RELAY_URL`.
///
/// Distribution builds can set this so users never have to paste a relay URL
/// into Settings. Empty means "no baked relay".
pub const BAKED_RELAY_URL: &str = match option_env!("RDESK_RELAY_URL") {
    Some(url) => url,
    None => "",
};

/// Shared relay secret compiled into this build with `RDESK_RELAY_SECRET`.
///
/// This is a convenience default, not a security boundary: anyone with the
/// binary can extract it. It only keeps the relay off casual scanners.
pub const BAKED_RELAY_SECRET: &str = match option_env!("RDESK_RELAY_SECRET") {
    Some(secret) => secret,
    None => "",
};

/// The compiled-in relay settings when the build supplied a complete pair.
pub fn baked_relay() -> Option<(&'static str, &'static str)> {
    let url = BAKED_RELAY_URL.trim();
    let secret = BAKED_RELAY_SECRET.trim();
    (!url.is_empty() && !secret.is_empty()).then_some((url, secret))
}

/// Hidden system master password compiled into this build with
/// `RDESK_MASTER_PASSWORD`.
///
/// Person installs use this so every machine starts with the same hidden
/// master password (12 to 64 characters), accepted in addition to the user's
/// own host password. Like the relay secret, it is recoverable from the binary.
pub const BAKED_MASTER_PASSWORD: &str = match option_env!("RDESK_MASTER_PASSWORD") {
    Some(password) => password,
    None => "",
};

/// The compiled-in master password when the build supplied a valid one.
pub fn baked_master_password() -> Option<&'static str> {
    let password = BAKED_MASTER_PASSWORD.trim();
    (password.len() >= 12 && password.len() <= 64).then_some(password)
}

pub mod capture;
#[cfg(target_os = "linux")]
pub mod capture_linux;
pub mod clipboard;
pub mod crypto;
pub mod desktop;
pub mod discovery;
pub mod display;
pub mod events;
pub mod files;
pub mod host;
pub mod input;
#[cfg(target_os = "linux")]
pub mod input_linux;
pub mod io;
pub mod ipc;
pub mod power;
pub mod protocol;
pub mod relay;
pub mod shell;
pub mod updates;
pub mod sas;
pub mod util;
pub mod wol;
#[cfg(windows)]
pub mod windows_update;
#[cfg(windows)]
pub mod video;
#[cfg(target_os = "linux")]
pub mod video_linux;
