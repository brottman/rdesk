//! Machine power operations requested by an authenticated viewer.
//!
//! Remote restart is intentionally a narrow operation: it only schedules an
//! immediate reboot and never exposes arbitrary commands. Windows uses
//! `shutdown.exe` with a short delay so the host can send its acknowledgement
//! before the connection drops; Linux asks systemd to reboot asynchronously.

/// Schedule an immediate restart of this machine.
pub fn request_restart() -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // Keep the helper window hidden when this is called from the GUI app.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let status = std::process::Command::new("shutdown.exe")
            .args(["/r", "/t", "1", "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|err| format!("Could not start shutdown.exe: {err}"))?;
        if status.success() {
            return Ok(());
        }
        return Err(match status.code() {
            Some(code) => format!("shutdown.exe failed with exit code {code}"),
            None => "shutdown.exe failed".to_string(),
        });
    }

    #[cfg(target_os = "linux")]
    {
        // `--no-block` queues the reboot through systemd and returns before the
        // machine goes down, leaving time for the protocol reply.
        let status = std::process::Command::new("systemctl")
            .args(["reboot", "--no-block"])
            .status()
            .map_err(|err| format!("Could not start systemctl: {err}"))?;
        if status.success() {
            return Ok(());
        }
        return Err(match status.code() {
            Some(code) => format!("systemctl reboot failed with exit code {code}"),
            None => "systemctl reboot failed".to_string(),
        });
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("Restarting the machine is only supported on Windows and Linux hosts".to_string())
    }
}
