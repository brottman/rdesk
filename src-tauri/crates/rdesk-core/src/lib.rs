//! Tauri-free core shared by the desktop app, the service, and the session agent.
//!
//! Everything here compiles without the Tauri runtime: the wire protocol, the
//! crypto and record framing, monitor capture, display-mode selection, Win32
//! input injection, the host session engine, and the status/approval boundary
//! the service implements over its IPC pipe.

/// Application version, shared by the desktop, service, and agent through the
/// workspace version.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod capture;
pub mod clipboard;
pub mod crypto;
pub mod desktop;
pub mod discovery;
pub mod display;
pub mod events;
pub mod files;
pub mod host;
pub mod input;
pub mod io;
pub mod ipc;
pub mod protocol;
pub mod relay;
pub mod sas;
pub mod util;
#[cfg(windows)]
pub mod video;
