//! Startup cleanup for stale rDesk egui GUI instances.
//!
//! Like the Tauri shell, launching a new build replaces any older interactive
//! copy for the same profile so the freshly launched binary always wins rather
//! than handing focus back to a stale build (for example an AppImage runner
//! cache after an update). Linux service and session-agent roles are left
//! alone, and on Linux other profiles using a different `RDESK_EGUI_CONFIG`
//! are not touched so isolated sessions can run side by side.

/// Stop any other interactive rDesk egui process for this profile.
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
    // Installed builds use rdesk.exe to match the Tauri package identity;
    // portable and AppImage-style copies still use rdesk-egui.exe.
    for image in ["rdesk.exe", "rdesk-egui.exe"] {
        let _ = std::process::Command::new("taskkill.exe")
            .args(["/F", "/IM", image, "/FI", &filter])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
}

#[cfg(target_os = "linux")]
fn stop_previous_linux() {
    use std::time::{Duration, Instant};

    let self_pid = std::process::id();
    let profile = current_profile();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    let mut stale = Vec::new();
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid != self_pid && is_gui_process(pid, &profile) {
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
        stale.retain(|&pid| process_alive(pid));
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
fn process_alive(pid: u32) -> bool {
    let rc = unsafe { libc::kill(pid as i32, 0) };
    if rc != 0 {
        return std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    }
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        if let Some(end) = stat.rfind(')') {
            let state = stat[end + 1..].trim_start().chars().next();
            if state == Some('Z') || state == Some('X') {
                return false;
            }
        }
    }
    true
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq, Eq)]
struct Profile(Option<String>);

#[cfg(target_os = "linux")]
fn current_profile() -> Profile {
    Profile(
        std::env::var("RDESK_EGUI_CONFIG")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
    )
}

#[cfg(target_os = "linux")]
fn process_profile(pid: u32) -> Option<Profile> {
    let bytes = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let mut value = None;
    for entry in bytes.split(|byte| *byte == 0) {
        if let Ok(text) = std::str::from_utf8(entry) {
            if let Some(raw) = text.strip_prefix("RDESK_EGUI_CONFIG=") {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    value = Some(trimmed.to_string());
                }
            }
        }
    }
    Some(Profile(value))
}

#[cfg(target_os = "linux")]
fn is_gui_process(pid: u32, profile: &Profile) -> bool {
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
    if !is_interactive_command(&args) {
        return false;
    }
    process_profile(pid).is_some_and(|other| &other == profile)
}

#[cfg(target_os = "linux")]
pub(crate) fn is_rdesk_executable(name: &str) -> bool {
    matches!(
        name,
        "rdesk-egui" | ".rdesk-egui-wrapped" | ".rdesk-egui-wrapped_"
    )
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
        assert!(is_rdesk_executable("rdesk-egui"));
        assert!(is_rdesk_executable(".rdesk-egui-wrapped"));
        assert!(!is_rdesk_executable("rdesk"));
        assert!(!is_rdesk_executable("rdesk-service"));
        assert!(!is_rdesk_executable("rdesk-agent"));
        assert!(!is_rdesk_executable("rdesk-egui-relay"));
    }

    #[test]
    fn leaves_linux_service_roles_running() {
        assert!(is_interactive_command(&args(&["rdesk-egui"])));
        assert!(!is_interactive_command(&args(&[
            "rdesk-egui",
            "--linux-daemon"
        ])));
        assert!(!is_interactive_command(&args(&[
            "rdesk-egui",
            "--linux-session-agent",
            "3"
        ])));
    }
}
