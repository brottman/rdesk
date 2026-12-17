//! Startup cleanup for stale rDesk GUI instances.
//!
//! The app is single-instance: launching a new build normally forwards focus
//! to an existing process and exits. If that process is an older build left
//! running in the tray or an AppImage runner cache, the old version can stay
//! on screen forever. Stop previous GUI instances before registering the
//! single-instance plugin so the freshly launched build always wins.

/// Stop any other interactive rDesk processes before this one starts.
pub fn stop_previous_instances() {
    #[cfg(windows)]
    stop_previous_windows();
    #[cfg(target_os = "linux")]
    stop_previous_linux();
}

#[cfg(windows)]
fn stop_previous_windows() {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let filter = format!("PID ne {}", std::process::id());
    let _ = std::process::Command::new("taskkill.exe")
        .args(["/F", "/IM", "rdesk.exe", "/FI", &filter])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(target_os = "linux")]
fn stop_previous_linux() {
    use std::time::{Duration, Instant};

    let self_pid = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    let mut stale = Vec::new();
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid != self_pid && is_gui_process(pid) {
            stale.push(pid);
        }
    }
    if stale.is_empty() {
        return;
    }

    for &pid in &stale {
        unsafe {
            libc::kill(pid as i32, libc::SIGTERM);
        }
    }

    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        stale.retain(|&pid| is_gui_process(pid));
        if stale.is_empty() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }

    for pid in stale {
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
}

#[cfg(target_os = "linux")]
fn is_gui_process(pid: u32) -> bool {
    let proc_dir = format!("/proc/{pid}");
    let Ok(exe) = std::fs::read_link(format!("{proc_dir}/exe")) else {
        return false;
    };
    let name = exe.file_name().and_then(|name| name.to_str()).unwrap_or("");
    if !is_rdesk_executable(name) {
        return false;
    }
    let cmdline = std::fs::read(format!("{proc_dir}/cmdline")).unwrap_or_default();
    let args: Vec<String> = cmdline
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).to_string())
        .collect();
    is_interactive_command(&args)
}

#[cfg(target_os = "linux")]
pub(crate) fn is_rdesk_executable(name: &str) -> bool {
    matches!(name, "rdesk" | ".rdesk-wrapped" | ".rdesk-wrapped_")
}

#[cfg(target_os = "linux")]
pub(crate) fn is_interactive_command(args: &[String]) -> bool {
    !args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--linux-daemon" | "--linux-service" | "--linux-session-agent"
        )
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn matches_only_the_interactive_gui_binary() {
        assert!(is_rdesk_executable("rdesk"));
        assert!(is_rdesk_executable(".rdesk-wrapped"));
        assert!(!is_rdesk_executable("rdesk-relay"));
        assert!(!is_rdesk_executable("rdesk-service"));
        assert!(!is_rdesk_executable("rdesk-agent"));
    }

    #[test]
    fn leaves_linux_service_roles_running() {
        assert!(is_interactive_command(&args(&["rdesk"])));
        assert!(!is_interactive_command(&args(&[
            "rdesk",
            "--linux-daemon"
        ])));
        assert!(!is_interactive_command(&args(&[
            "rdesk",
            "--linux-session-agent",
            "3"
        ])));
    }
}
