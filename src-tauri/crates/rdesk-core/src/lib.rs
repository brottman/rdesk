//! Tauri-free core shared by the desktop app, the service, and the session agent.
//!
//! Everything here compiles without the Tauri runtime: the wire protocol, the
//! crypto and record framing, monitor capture, display-mode selection, and
//! Win32 input injection.

pub mod capture;
pub mod crypto;
pub mod display;
pub mod input;
pub mod protocol;
pub mod util;
