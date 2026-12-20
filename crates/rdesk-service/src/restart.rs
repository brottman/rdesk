//! Restart helper for the service.
//!
//! A service cannot stop and restart itself in one process: once it stops, the
//! process is gone. The UI asks the service to restart; the service spawns this
//! detached copy with `--restart-helper` and then stops. The helper (running as
//! SYSTEM, like the service) waits for the stop, then starts the service again.

use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;

use crate::SERVICE_NAME;

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Start the detached helper. The service then cancels its own run loop.
pub fn spawn() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("could not locate the service binary: {err}"))?;
    Command::new(exe)
        .arg("--restart-helper")
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("could not start the restart helper: {err}"))
}

/// Runs in the detached child. Stops the service if it is still running and
/// then starts it, retrying until the SCM accepts the start.
pub fn run_helper() {
    std::thread::sleep(Duration::from_secs(1));
    let _ = Command::new("sc.exe")
        .args(["stop", SERVICE_NAME])
        .output();

    for _ in 0..40 {
        match Command::new("sc.exe")
            .args(["start", SERVICE_NAME])
            .output()
        {
            Ok(output) if output.status.success() => return,
            _ => std::thread::sleep(Duration::from_millis(750)),
        }
    }
}
