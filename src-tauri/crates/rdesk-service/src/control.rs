use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

use rdesk_core::ipc::{AgentControl, ServiceControl};

use crate::log;
use crate::pipe;
use crate::ui::UiHub;

/// Accepts one agent control connection per session. The agent sends approval
/// requests here; the service forwards them to the UI pipe and returns the
/// decision.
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
        let (read, mut write) = tokio::io::split(server);
        let mut lines = BufReader::new(read).lines();

        loop {
            tokio::select! {
                _ = cancel.cancelled() => return,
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
                            allow_input,
                        }) => {
                            hub.update(|status| {
                                status.fps = fps;
                                status.kbps = kbps;
                                status.width = width;
                                status.height = height;
                                status.allow_input = allow_input;
                            });
                        }
                        Ok(AgentControl::ApprovalRequest {
                            request_id,
                            peer,
                            name,
                            code,
                        }) => {
                            let decision = hub.request_approval(
                                request_id.clone(),
                                peer.clone(),
                                name.clone(),
                                code.clone(),
                            );
                            let accepted = match decision {
                                Some(receiver) => {
                                    // The host session has its own 60s timeout;
                                    // give the UI a moment longer, then deny.
                                    match tokio::time::timeout(
                                        Duration::from_secs(70),
                                        receiver,
                                    )
                                    .await
                                    {
                                        Ok(Ok(value)) => value,
                                        _ => false,
                                    }
                                }
                                None => {
                                    log::write(format!(
                                        "denying approval from {peer} ({name}): no UI attached"
                                    ));
                                    false
                                }
                            };
                            let reply = ServiceControl::ApprovalDecision {
                                request_id,
                                accepted,
                            };
                            if write_control(&mut write, &reply).await.is_err() {
                                break;
                            }
                        }
                        Err(err) => {
                            log::write(format!("invalid agent control message: {err}"));
                        }
                    }
                }
            }
        }

        log::write("agent control disconnected");
        hub.deny_all();
    }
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
