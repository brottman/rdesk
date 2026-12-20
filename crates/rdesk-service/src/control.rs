use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use rdesk_core::ipc::{AgentControl, ServiceControl};

use crate::log;
use crate::pipe;
use crate::ui::UiHub;

/// Accepts one agent control connection per session and handles the connections
/// concurrently, so multiple viewers can request approvals independently.
pub async fn serve(
    pipe_name: &'static str,
    sddl: String,
    hub: Arc<UiHub>,
    cancel: CancellationToken,
) {
    loop {
        if cancel.is_cancelled() {
            break;
        }
        let Some(server) = pipe::accept(
            "control",
            pipe_name,
            sddl.clone(),
            cancel.clone(),
            Duration::from_secs(60),
        )
        .await
        else {
            continue;
        };

        log::write("agent control connected");
        let task_hub = hub.clone();
        let task_cancel = cancel.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_connection(server, task_hub, task_cancel).await {
                log::write(format!("agent control ended: {err}"));
            }
        });
    }
}

async fn handle_connection(
    server: NamedPipeServer,
    hub: Arc<UiHub>,
    cancel: CancellationToken,
) -> Result<(), String> {
    let (read, write) = tokio::io::split(server);
    let (reply_tx, mut reply_rx) = mpsc::unbounded_channel::<ServiceControl>();
    let writer = tokio::spawn(async move {
        let mut write = write;
        while let Some(reply) = reply_rx.recv().await {
            if write_control(&mut write, &reply).await.is_err() {
                break;
            }
        }
    });
    hub.register_agent_control(reply_tx.clone());

    let mut lines = BufReader::new(read).lines();
    let mut pending_requests: HashSet<String> = HashSet::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            line = lines.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(err) => {
                        log::write(format!("agent control read failed: {err}"));
                        break;
                    }
                };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<AgentControl>(&line) {
                    Ok(AgentControl::Hello { pid }) => {
                        log::write(format!("agent control hello: pid {pid}"));
                    }
                    Ok(AgentControl::Stats {
                        fps,
                        kbps,
                        width,
                        height,
                        allow_input: _,
                        view_only,
                    }) => {
                        if !view_only {
                            hub.update(|status| {
                                status.fps = fps;
                                status.kbps = kbps;
                                status.width = width;
                                status.height = height;
                            });
                        }
                    }
                    Ok(AgentControl::Indicator { visible }) => {
                        hub.update(|status| status.indicator_active = visible);
                    }
                    Ok(AgentControl::ApprovalRequest {
                        request_id,
                        peer,
                        name,
                        code,
                    }) => {
                        pending_requests.insert(request_id.clone());
                        // Register the pending prompt synchronously so an
                        // immediately following ApprovalClosed cannot race
                        // ahead of the UI event.
                        let decision = hub.request_approval(
                            request_id.clone(),
                            peer.clone(),
                            name.clone(),
                            code.clone(),
                        );
                        let reply_tx = reply_tx.clone();
                        match decision {
                            Some(receiver) => {
                                tokio::spawn(async move {
                                    // The host session has its own 60s timeout;
                                    // give the UI a moment longer, then deny.
                                    let accepted = match tokio::time::timeout(
                                        Duration::from_secs(70),
                                        receiver,
                                    )
                                    .await
                                    {
                                        Ok(Ok(value)) => value,
                                        _ => false,
                                    };
                                    let _ = reply_tx.send(
                                        ServiceControl::ApprovalDecision {
                                            request_id,
                                            accepted,
                                        },
                                    );
                                });
                            }
                            None => {
                                log::write(format!(
                                    "denying approval from {peer} ({name}): no UI attached"
                                ));
                                let _ = reply_tx.send(ServiceControl::ApprovalDecision {
                                    request_id,
                                    accepted: false,
                                });
                            }
                        }
                    }
                    Ok(AgentControl::ApprovalClosed { request_id }) => {
                        pending_requests.remove(&request_id);
                        hub.close_approval(&request_id);
                    }
                    Ok(AgentControl::RequestUpdate) => {
                        hub.request_update_install();
                        log::write("viewer requested an immediate host update");
                    }
                    Ok(AgentControl::RequestRestart) => {
                        match rdesk_core::power::request_restart() {
                            Ok(()) => log::write("viewer requested a machine restart; restart scheduled"),
                            Err(err) => log::write(format!("machine restart failed: {err}")),
                        }
                    }
                    Ok(AgentControl::SendSas) => {
                        // The service process is a real Windows service, so
                        // it can generate SAS under the services-only
                        // SoftwareSASGeneration policy. The session agent
                        // is a child process and cannot.
                        let result = if !rdesk_core::sas::allowed() {
                            Err("SoftwareSASGeneration is disabled".to_string())
                        } else {
                            rdesk_core::sas::send()
                        };
                        let message = match &result {
                            Ok(()) => "Ctrl+Alt+Del sent by the service".to_string(),
                            Err(err) => format!("Could not send Ctrl+Alt+Del: {err}"),
                        };
                        log::write(format!("service SAS: {message}"));
                        let _ = reply_tx.send(ServiceControl::SasResult {
                            ok: result.is_ok(),
                            message,
                        });
                    }
                    Err(err) => {
                        log::write(format!("invalid agent control message: {err}"));
                    }
                }
            }
        }
    }

    writer.abort();
    hub.unregister_agent_control(&reply_tx);
    for request_id in pending_requests {
        hub.close_approval(&request_id);
    }
    log::write("agent control disconnected");
    Ok(())
}

async fn write_control<W: AsyncWrite + Unpin>(
    write: &mut W,
    message: &ServiceControl,
) -> Result<(), String> {
    let mut line = serde_json::to_vec(message)
        .map_err(|err| format!("could not encode the control message: {err}"))?;
    line.push(b'\n');
    write
        .write_all(&line)
        .await
        .map_err(|err| format!("could not write the control message: {err}"))
}
