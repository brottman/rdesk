#![windows_subsystem = "windows"]

//! rDesk session agent.
//!
//! The service launches this binary as SYSTEM inside the console session. It
//! connects to the host pipe and waits for a viewer. The service then sends a
//! `SessionStart` line and proxies the viewer's bytes over the same pipe; the
//! agent runs the normal `rdesk_core::host::session` on it.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::AsyncWriteExt;
use tokio::net::windows::named_pipe::ClientOptions;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use rdesk_core::capture::{enable_dpi_awareness, list_monitors, Monitor};
use rdesk_core::events::{ApprovalRequest, HostEvents, HostStatusUpdate};
use rdesk_core::host::{session, SessionConfig};
use rdesk_core::ipc::{read_line, AgentHello, SessionStart, HOST_PIPE};

#[tokio::main]
async fn main() {
    enable_dpi_awareness();
    let log_path = parse_log_path();
    log(&log_path, "agent starting");

    let mut failures = 0;
    loop {
        match run_once(&log_path).await {
            Ok(()) => {
                // One agent process per session; the service relaunches after
                // the viewer disconnects.
                log(&log_path, "session finished; exiting");
                break;
            }
            Err(err) => {
                log(&log_path, format!("session failed: {err}"));
                failures += 1;
                if failures >= 3 {
                    log(&log_path, "giving up after 3 failures");
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn run_once(log_path: &PathBuf) -> Result<(), String> {
    let mut client = ClientOptions::new()
        .open(HOST_PIPE)
        .map_err(|err| format!("could not open {HOST_PIPE}: {err}"))?;

    let hello = AgentHello {
        agent: format!("rdesk-agent {}", rdesk_core::APP_VERSION),
        pid: std::process::id(),
    };
    let mut hello = serde_json::to_vec(&hello).map_err(|err| err.to_string())?;
    hello.push(b'\n');
    client
        .write_all(&hello)
        .await
        .map_err(|err| format!("could not write the agent hello: {err}"))?;

    let start = read_line(&mut client).await?;
    let start: SessionStart =
        serde_json::from_str(&start).map_err(|err| format!("invalid SessionStart: {err}"))?;
    log(
        log_path,
        format!(
            "session start: peer={} monitor={} allow_input={}",
            start.peer, start.monitor, start.allow_input
        ),
    );

    let monitor = pick_monitor(start.monitor)?;
    let config = SessionConfig {
        id: start.id,
        password: Arc::new(Mutex::new(start.password)),
        hostname: start.hostname,
        monitor,
        allow_input: Arc::new(AtomicBool::new(start.allow_input)),
    };
    let events = Arc::new(AgentEvents {
        log_path: log_path.clone(),
    });
    let cancel = CancellationToken::new();
    session(events, config, Box::new(client), start.peer, cancel).await?;
    Ok(())
}

fn pick_monitor(index: usize) -> Result<Monitor, String> {
    let monitors = list_monitors()?;
    monitors
        .get(index)
        .cloned()
        .or_else(|| monitors.first().cloned())
        .ok_or_else(|| "no display is available for capture".to_string())
}

struct AgentEvents {
    log_path: PathBuf,
}

impl HostEvents for AgentEvents {
    fn log(&self, message: String) {
        log(&self.log_path, message);
    }

    fn error(&self, message: String) {
        log(&self.log_path, format!("host error: {message}"));
    }

    fn status(&self, update: HostStatusUpdate) {
        log(&self.log_path, format!("status: {update:?}"));
    }

    fn open_approval(
        &self,
        request: ApprovalRequest,
    ) -> Result<oneshot::Receiver<bool>, String> {
        // M2 is password-only. The UI-prompt bridge is M3.
        log(
            &self.log_path,
            format!(
                "denying approval request from {} ({}); password-only in service mode",
                request.peer, request.name
            ),
        );
        let (sender, receiver) = oneshot::channel();
        let _ = sender.send(false);
        Ok(receiver)
    }

    fn close_approval(&self, _request_id: &str) {}
}

fn parse_log_path() -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|arg| arg == "--log")
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(
                std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string()),
            )
            .join("rDesk")
            .join("logs")
            .join("agent.log")
        })
}

fn log(path: &PathBuf, message: impl AsRef<str>) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or(0);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{stamp} {}", message.as_ref());
    }
}
