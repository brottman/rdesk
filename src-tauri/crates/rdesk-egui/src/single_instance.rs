//! Single-instance guard for the egui desktop app.
//!
//! A second launch hands focus to the running window (which may be hidden in
//! the tray) and exits immediately. Linux/macOS use a Unix domain socket in the
//! runtime directory; Windows uses a localhost TCP listener derived from the
//! per-user config path. `RDESK_EGUI_INSTANCE_SOCKET` overrides the Unix path
//! (and is useful for running isolated test instances side by side).

use std::sync::mpsc::{self, Receiver};
#[cfg(unix)]
use std::sync::{Arc, Mutex};

use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceMessage {
    Show,
    Settings,
    CheckUpdates,
}

pub struct InstanceHandle {
    rx: Option<Receiver<InstanceMessage>>,
    #[cfg(unix)]
    path: Option<std::path::PathBuf>,
    #[cfg(unix)]
    wake: Arc<Mutex<Option<egui::Context>>>,
}

impl InstanceHandle {
    pub fn poll(&self) -> Vec<InstanceMessage> {
        let Some(rx) = self.rx.as_ref() else {
            return Vec::new();
        };
        let mut messages = Vec::new();
        while let Ok(message) = rx.try_recv() {
            messages.push(message);
        }
        messages
    }

    #[cfg(unix)]
    pub fn attach_context(&self, ctx: &egui::Context) {
        if let Ok(mut slot) = self.wake.lock() {
            *slot = Some(ctx.clone());
        }
    }

    #[cfg(not(unix))]
    pub fn attach_context(&self, _ctx: &egui::Context) {}
}

impl Drop for InstanceHandle {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub enum Claim {
    Primary(InstanceHandle),
    Secondary,
}

pub fn claim() -> Claim {
    #[cfg(unix)]
    {
        claim_unix()
    }
    #[cfg(windows)]
    {
        claim_windows()
    }
    #[cfg(not(any(unix, windows)))]
    {
        Claim::Primary(InstanceHandle { rx: None })
    }
}

pub fn request_payload() -> &'static str {
    "show\n"
}

#[cfg(unix)]
fn socket_path() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("RDESK_EGUI_INSTANCE_SOCKET") {
        if !path.trim().is_empty() {
            return std::path::PathBuf::from(path);
        }
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    let key = crate::config::config_path().to_string_lossy().to_string();
    let hash = crate::config::sha256_hex(&key);
    let name = format!("rdesk-egui-{}.sock", &hash[..16]);
    base.join(name)
}

#[cfg(unix)]
fn claim_unix() -> Claim {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    let path = socket_path();

    if let Ok(mut stream) = UnixStream::connect(&path) {
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
        let _ = stream.write_all(request_payload().as_bytes());
        let _ = stream.flush();
        return Claim::Secondary;
    }

    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!(
                "rdesk: single-instance socket {} unavailable ({err}); continuing without it",
                path.display()
            );
            return Claim::Primary(InstanceHandle {
                rx: None,
                path: None,
                wake: Arc::new(Mutex::new(None)),
            });
        }
    };
    let (tx, rx) = mpsc::channel();
    let wake = Arc::new(Mutex::new(None::<egui::Context>));
    let thread_wake = wake.clone();
    let _ = std::thread::Builder::new()
        .name("rdesk-single-instance".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                let mut payload = String::new();
                let _ = stream.read_to_string(&mut payload);
                let message = match payload.trim() {
                    "settings" => InstanceMessage::Settings,
                    "check-updates" => InstanceMessage::CheckUpdates,
                    _ => InstanceMessage::Show,
                };
                let _ = tx.send(message);
                if let Ok(slot) = thread_wake.lock() {
                    if let Some(ctx) = slot.as_ref() {
                        ctx.request_repaint();
                    }
                }
            }
        });
    Claim::Primary(InstanceHandle {
        rx: Some(rx),
        path: Some(path),
        wake,
    })
}

#[cfg(windows)]
fn local_port() -> u16 {
    if let Ok(value) = std::env::var("RDESK_EGUI_INSTANCE_PORT") {
        if let Ok(port) = value.parse::<u16>() {
            if port >= 1024 {
                return port;
            }
        }
    }
    let key = crate::config::config_path().to_string_lossy().to_string();
    let hash = crate::config::sha256_hex(&key);
    let raw = u16::from_str_radix(&hash[..4], 16).unwrap_or(0);
    45000 + (raw % 15000)
}

#[cfg(windows)]
fn claim_windows() -> Claim {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    let port = local_port();
    let addr = format!("127.0.0.1:{port}");
    if let Ok(mut stream) = TcpStream::connect_timeout(
        &addr
            .parse()
            .unwrap_or_else(|_| ([127, 0, 0, 1], port).into()),
        Duration::from_millis(300),
    ) {
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let _ = stream.write_all(request_payload().as_bytes());
        let _ = stream.flush();
        return Claim::Secondary;
    }
    let listener = match TcpListener::bind(&addr) {
        Ok(listener) => listener,
        Err(_) => return Claim::Primary(InstanceHandle { rx: None }),
    };
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("rdesk-single-instance".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let mut payload = String::new();
                let _ = stream.read_to_string(&mut payload);
                let message = match payload.trim() {
                    "settings" => InstanceMessage::Settings,
                    "check-updates" => InstanceMessage::CheckUpdates,
                    _ => InstanceMessage::Show,
                };
                let _ = tx.send(message);
            }
        });
    Claim::Primary(InstanceHandle { rx: Some(rx) })
}
