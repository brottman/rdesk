//! Remote CLI sessions for the host engine.
//!
//! The viewer can ask an authenticated, full-control session for an
//! interactive command line. Windows hosts open PowerShell and Linux hosts
//! open bash. The process is tied to the host session and is terminated when
//! the viewer closes the CLI panel or the session ends.

use std::path::PathBuf;
use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};
use tokio::sync::mpsc::UnboundedSender;

use crate::protocol::ServerMsg;

/// Name of the shell this host can open, or empty when unsupported.
pub fn shell_name() -> &'static str {
    #[cfg(windows)]
    {
        "PowerShell"
    }
    #[cfg(target_os = "linux")]
    {
        "bash"
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        ""
    }
}

#[cfg(windows)]
fn shell_command() -> Result<(Command, &'static str), String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new("powershell.exe");
    command.args(["-NoLogo", "-NoProfile", "-Command", "-"]);
    command.creation_flags(CREATE_NO_WINDOW);
    Ok((command, "PowerShell"))
}

#[cfg(target_os = "linux")]
fn shell_command() -> Result<(Command, &'static str), String> {
    let mut command = Command::new("bash");
    command.args(["--noprofile", "--norc"]);
    Ok((command, "bash"))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn shell_command() -> Result<(Command, &'static str), String> {
    Err("Remote CLI is only supported on Windows and Linux hosts".to_string())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
}

async fn read_output<R: AsyncRead + Unpin>(
    mut reader: R,
    ctrl: UnboundedSender<ServerMsg>,
) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                let data = String::from_utf8_lossy(&buffer[..read]).to_string();
                if !data.is_empty() && ctrl.send(ServerMsg::ShellOutput { data }).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

/// A running interactive shell process. Dropping it stops the process.
pub struct ShellSession {
    stdin: Option<ChildStdin>,
    stop: Option<UnboundedSender<()>>,
    name: &'static str,
}

impl ShellSession {
    pub fn spawn(ctrl: UnboundedSender<ServerMsg>) -> Result<Self, String> {
        let (mut command, name) = shell_command()?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(home) = home_dir() {
            command.current_dir(home);
        }
        let mut child = command
            .spawn()
            .map_err(|err| format!("Could not start {name}: {err}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("{name} did not provide stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{name} did not provide stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| format!("{name} did not provide stderr"))?;

        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let output_ctrl = ctrl.clone();
        let stdout_task = tokio::spawn(read_output(stdout, output_ctrl.clone()));
        let stderr_task = tokio::spawn(read_output(stderr, output_ctrl.clone()));

        tokio::spawn(async move {
            let status = tokio::select! {
                waited = child.wait() => Some(waited),
                _ = stop_rx.recv() => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    None
                }
            };
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            if let Some(waited) = status {
                let message = match waited {
                    Ok(status) => match status.code() {
                        Some(code) => format!("{name} exited with code {code}"),
                        None => format!("{name} exited"),
                    },
                    Err(err) => format!("{name} failed: {err}"),
                };
                let _ = output_ctrl.send(ServerMsg::ShellExited { message });
            }
        });

        Ok(Self {
            stdin: Some(stdin),
            stop: Some(stop_tx),
            name,
        })
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub async fn write(&mut self, data: &str) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("The remote CLI is no longer running".to_string());
        };
        stdin
            .write_all(data.as_bytes())
            .await
            .map_err(|err| format!("Could not write to the remote CLI: {err}"))?;
        stdin
            .flush()
            .await
            .map_err(|err| format!("Could not flush the remote CLI: {err}"))
    }

    /// Closes stdin so a shell reading queued input exits after processing it.
    pub fn close_stdin(&mut self) {
        self.stdin.take();
    }

    pub fn stop(&mut self) {
        self.stdin.take();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for ShellSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;

    #[tokio::test]
    async fn bash_session_round_trips_output() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut session = ShellSession::spawn(tx).expect("spawn bash");
        session.write("echo rdesk-shell-ok\n").await.expect("write");
        let mut output = String::new();
        timeout(Duration::from_secs(5), async {
            while !output.contains("rdesk-shell-ok") {
                match rx.recv().await {
                    Some(ServerMsg::ShellOutput { data }) => output.push_str(&data),
                    Some(_) => {}
                    None => break,
                }
            }
        })
        .await
        .expect("shell output timeout");
        assert!(output.contains("rdesk-shell-ok"), "{output:?}");
        session.stop();
    }
}
