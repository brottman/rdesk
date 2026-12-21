#![windows_subsystem = "windows"]

//! rDesk session agent.
//!
//! The service launches this binary as SYSTEM inside the console session. It
//! connects to the host pipe and waits for a viewer. The service then sends a
//! `SessionStart` line and proxies the viewer's bytes over the same pipe; the
//! agent runs the normal `rdesk_core::host::session` on it.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use rdesk_core::capture::{enable_dpi_awareness, list_monitors, Monitor};
use rdesk_core::events::{ApprovalRequest, HostEvents, HostIndicatorUpdate, HostStatusUpdate};
use rdesk_core::host::{session, SessionConfig};
use rdesk_core::ipc::{
    read_line, AgentControl, AgentHello, ServiceControl, SessionStart, CONTROL_PIPE, HOST_PIPE,
};

mod indicator;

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

    let allow_input = Arc::new(AtomicBool::new(start.allow_input));
    let control = connect_control(log_path, allow_input.clone()).await;
    let monitor = pick_monitor(start.monitor)?;
    let master_password = if start.master_password.is_empty() {
        None
    } else {
        Some(start.master_password)
    };
    let config = SessionConfig {
        id: start.id,
        password: Arc::new(Mutex::new(start.password)),
        master_password: Arc::new(Mutex::new(master_password)),
        hostname: start.hostname,
        monitor,
        allow_input: allow_input.clone(),
        view_only: start.view_only,
        desktop_following: true,
    };
    let indicator = Arc::new(indicator::Indicator::new(log_path));
    let events = Arc::new(AgentEvents {
        log_path: log_path.clone(),
        control,
        view_only: start.view_only,
        indicator: indicator.clone(),
    });
    let cancel = CancellationToken::new();
    session(events, config, Box::new(client), start.peer, cancel).await?;
    Ok(())
}

async fn connect_control(
    log_path: &Path,
    allow_input: Arc<AtomicBool>,
) -> Option<mpsc::UnboundedSender<ControlCommand>> {
    for _ in 0..15 {
        match ClientOptions::new().open(CONTROL_PIPE) {
            Ok(client) => return Some(spawn_control(client, log_path.to_path_buf(), allow_input)),
            Err(err) => {
                log(
                    log_path,
                    format!("control pipe not ready: {err}"),
                );
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    log(log_path, "continuing without a control pipe; approvals will be denied");
    None
}

fn pick_monitor(index: usize) -> Result<Monitor, String> {
    let monitors = list_monitors()?;
    rdesk_core::capture::choose_monitor(&monitors, index)
        .ok_or_else(|| "no display is available for capture".to_string())
}

struct AgentEvents {
    log_path: PathBuf,
    control: Option<mpsc::UnboundedSender<ControlCommand>>,
    view_only: bool,
    indicator: Arc<indicator::Indicator>,
}

enum ControlCommand {
    Approval {
        request: ApprovalRequest,
        decision: oneshot::Sender<bool>,
    },
    CloseApproval {
        request_id: String,
    },
    Status {
        fps: f32,
        kbps: f32,
        width: u32,
        height: u32,
        allow_input: bool,
        view_only: bool,
    },
    Indicator {
        visible: bool,
    },
    RequestUpdate,
    RequestRestart,
    SendSas,
}

fn spawn_control(
    client: NamedPipeClient,
    log_path: PathBuf,
    allow_input: Arc<AtomicBool>,
) -> mpsc::UnboundedSender<ControlCommand> {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(client);
        let hello = AgentControl::Hello {
            pid: std::process::id(),
        };
        if write_agent_control(&mut write, &hello).await.is_err() {
            return;
        }
        let mut lines = BufReader::new(read).lines();
        let mut pending: HashMap<String, oneshot::Sender<bool>> = HashMap::new();
        loop {
            tokio::select! {
                Some(command) = receiver.recv() => {
                    match command {
                        ControlCommand::Approval { request, decision } => {
                            pending.insert(request.request_id.clone(), decision);
                            let message = AgentControl::ApprovalRequest {
                                request_id: request.request_id,
                                peer: request.peer,
                                name: request.name,
                                code: request.code,
                            };
                            if write_agent_control(&mut write, &message).await.is_err() {
                                break;
                            }
                        }
                        ControlCommand::CloseApproval { request_id } => {
                            pending.remove(&request_id);
                            let message = AgentControl::ApprovalClosed { request_id };
                            if write_agent_control(&mut write, &message).await.is_err() {
                                break;
                            }
                        }
                        ControlCommand::Status {
                            fps,
                            kbps,
                            width,
                            height,
                            allow_input,
                            view_only,
                        } => {
                            let message = AgentControl::Stats {
                                fps,
                                kbps,
                                width,
                                height,
                                allow_input,
                                view_only,
                            };
                            if write_agent_control(&mut write, &message).await.is_err() {
                                break;
                            }
                        }
                        ControlCommand::Indicator { visible } => {
                            if write_agent_control(
                                &mut write,
                                &AgentControl::Indicator { visible },
                            )
                            .await
                            .is_err()
                            {
                                break;
                            }
                        }
                        ControlCommand::RequestUpdate => {
                            if write_agent_control(&mut write, &AgentControl::RequestUpdate)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        ControlCommand::RequestRestart => {
                            if write_agent_control(&mut write, &AgentControl::RequestRestart)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        ControlCommand::SendSas => {
                            if write_agent_control(&mut write, &AgentControl::SendSas)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
                line = lines.next_line() => {
                    match line {
                        Ok(Some(line)) => {
                            match serde_json::from_str::<ServiceControl>(&line) {
                                Ok(ServiceControl::ApprovalDecision { request_id, accepted }) => {
                                    if let Some(decision) = pending.remove(&request_id) {
                                        let _ = decision.send(accepted);
                                    }
                                }
                                Ok(ServiceControl::SasResult { ok, message }) => {
                                    log(
                                        &log_path,
                                        format!("service SAS result ({ok}): {message}"),
                                    );
                                }
                                Ok(ServiceControl::InputEnabled { enabled }) => {
                                    allow_input.store(enabled, Ordering::Relaxed);
                                    log(
                                        &log_path,
                                        format!("service input enabled={enabled}"),
                                    );
                                }
                                Err(_) => {}
                            }
                        }
                        _ => break,
                    }
                }
            }
        }
        log(&log_path, "control pipe closed");
    });
    sender
}

async fn write_agent_control<W: tokio::io::AsyncWrite + Unpin>(
    write: &mut W,
    message: &AgentControl,
) -> Result<(), String> {
    let mut line = serde_json::to_vec(message)
        .map_err(|err| format!("could not encode the control message: {err}"))?;
    line.push(b'\n');
    write
        .write_all(&line)
        .await
        .map_err(|err| format!("could not write the control message: {err}"))
}

impl AgentEvents {
    fn report_indicator(&self, visible: bool) {
        // Secondary viewers are always view-only; only the primary session
        // controls the service's host presence state.
        if self.view_only {
            return;
        }
        if let Some(control) = &self.control {
            let _ = control.send(ControlCommand::Indicator { visible });
        }
    }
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
        if let HostStatusUpdate::Stats {
            fps,
            kbps,
            width,
            height,
            allow_input,
        } = update
        {
            if let Some(control) = &self.control {
                let _ = control.send(ControlCommand::Status {
                    fps,
                    kbps,
                    width,
                    height,
                    allow_input,
                    view_only: self.view_only,
                });
            }
        }
    }

    fn indicator(&self, update: HostIndicatorUpdate) {
        match update {
            HostIndicatorUpdate::Active { device } => {
                log(&self.log_path, format!("host banner active: device={device}"));
                self.indicator.show(Some(device));
                self.report_indicator(true);
            }
            HostIndicatorUpdate::Peer { device } => {
                self.indicator.set_device(device);
            }
            HostIndicatorUpdate::Hidden => {
                log(&self.log_path, "host banner hidden");
                self.indicator.hide();
                self.report_indicator(false);
            }
        }
    }

    fn open_approval(
        &self,
        request: ApprovalRequest,
    ) -> Result<oneshot::Receiver<bool>, String> {
        let Some(control) = &self.control else {
            log(
                &self.log_path,
                format!(
                    "denying approval from {} ({}): no control pipe",
                    request.peer, request.name
                ),
            );
            let (sender, receiver) = oneshot::channel();
            let _ = sender.send(false);
            return Ok(receiver);
        };
        let (sender, receiver) = oneshot::channel();
        if control
            .send(ControlCommand::Approval {
                request,
                decision: sender,
            })
            .is_err()
        {
            log(&self.log_path, "control pipe is gone; denying approval");
            let (sender, receiver) = oneshot::channel();
            let _ = sender.send(false);
            return Ok(receiver);
        }
        Ok(receiver)
    }

    fn close_approval(&self, request_id: &str) {
        if let Some(control) = &self.control {
            let _ = control.send(ControlCommand::CloseApproval {
                request_id: request_id.to_string(),
            });
        }
    }

    fn send_sas(&self) -> Result<(), String> {
        let Some(control) = &self.control else {
            return Err("the service control pipe is unavailable".to_string());
        };
        control
            .send(ControlCommand::SendSas)
            .map_err(|_| "the service control pipe is gone".to_string())
    }

    fn request_update(&self) -> Result<(), String> {
        let Some(control) = &self.control else {
            return Err("the service control pipe is unavailable".to_string());
        };
        control
            .send(ControlCommand::RequestUpdate)
            .map_err(|_| "the service control pipe is gone".to_string())
    }

    fn request_restart(&self) -> Result<(), String> {
        let Some(control) = &self.control else {
            return Err("the service control pipe is unavailable".to_string());
        };
        control
            .send(ControlCommand::RequestRestart)
            .map_err(|_| "the service control pipe is gone".to_string())
    }

    fn request_windows_update(&self) -> Result<String, String> {
        let result = rdesk_core::windows_update::start();
        match &result {
            Ok(message) => log(&self.log_path, format!("Windows Update: {message}")),
            Err(err) => log(&self.log_path, format!("Windows Update failed to start: {err}")),
        }
        result
    }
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

fn log(path: &std::path::Path, message: impl AsRef<str>) {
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
