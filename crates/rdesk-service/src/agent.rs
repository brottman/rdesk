use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, DuplicateTokenEx, LookupPrivilegeValueW, SetTokenInformation,
    SecurityImpersonation, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_ALL_ACCESS, TOKEN_PRIVILEGES, TOKEN_QUERY, TokenPrimary, TokenSessionId,
};
use windows_sys::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, STARTUPINFOW,
};

use rdesk_core::io::BoxedIo;
use rdesk_core::ipc::{read_line, SessionStart};
use rdesk_core::util;

use crate::log;
use crate::pipe;
use crate::ui::UiHub;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_VIEWERS: usize = 4;

/// Launches an agent per accepted viewer. The first active viewer has input;
/// additional viewers are view-only. One agent process handles one session and
/// exits when its viewer leaves.
pub async fn supervise(
    data_dir: PathBuf,
    mut viewers: mpsc::Receiver<(BoxedIo, String)>,
    sddl: String,
    cancel: CancellationToken,
    hub: Arc<UiHub>,
) {
    let active = Arc::new(AtomicUsize::new(0));
    let interactive_active = Arc::new(AtomicBool::new(false));

    loop {
        let viewer = tokio::select! {
            _ = cancel.cancelled() => break,
            viewer = viewers.recv() => viewer,
        };
        let Some((stream, peer)) = viewer else {
            break;
        };

        let current = hub.config();
        let count = active.load(Ordering::Acquire);
        if count > 0 && !current.allow_multiple_viewers {
            log::write(format!(
                "viewer {peer} rejected: multiple viewers are disabled"
            ));
            drop(stream);
            continue;
        }
        if count >= MAX_VIEWERS {
            log::write(format!(
                "viewer {peer} rejected: maximum {MAX_VIEWERS} viewers"
            ));
            drop(stream);
            continue;
        }

        let primary = interactive_active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        active.fetch_add(1, Ordering::AcqRel);
        hub.update(|status| {
            status.session_active = true;
            status.agent_connected = true;
            if primary {
                status.peer = Some(peer.clone());
                // The primary agent reports Active once the viewer asks for a
                // screen stream; never inherit a previous session's banner.
                status.indicator_active = false;
            }
        });

        let start = SessionStart {
            id: current.id,
            password: current.password,
            master_password: current.master_password,
            hostname: util::hostname(),
            monitor: current.monitor_index,
            allow_input: primary && current.allow_input,
            view_only: !primary,
            peer: peer.clone(),
        };

        let task_hub = hub.clone();
        let task_data_dir = data_dir.clone();
        let task_sddl = sddl.clone();
        let task_cancel = cancel.clone();
        let task_active = active.clone();
        let task_interactive = interactive_active.clone();
        tokio::spawn(async move {
            if let Err(err) = proxy_viewer(
                &task_data_dir,
                stream,
                peer.clone(),
                start,
                task_sddl,
                task_cancel.clone(),
            )
            .await
            {
                if !task_cancel.is_cancelled() {
                    log::write(format!("viewer {peer} session failed: {err}"));
                }
            }
            if primary {
                task_interactive.store(false, Ordering::Release);
            }
            let remaining = task_active
                .fetch_sub(1, Ordering::AcqRel)
                .saturating_sub(1);
            if remaining == 0 {
                task_hub.update(|status| {
                    status.agent_connected = false;
                    status.session_active = false;
                    status.indicator_active = false;
                    status.peer = None;
                    status.fps = 0.0;
                    status.kbps = 0.0;
                });
            } else if primary {
                // Remaining viewers are view-only secondaries, so no banner
                // should stay visible after the primary session ends.
                task_hub.update(|status| {
                    status.peer = None;
                    status.indicator_active = false;
                });
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        });
    }

    log::write("agent supervisor stopped");
}

async fn proxy_viewer(
    data_dir: &Path,
    stream: BoxedIo,
    peer: String,
    start: SessionStart,
    sddl: String,
    cancel: CancellationToken,
) -> Result<(), String> {
    let pid = launch(data_dir)?;
    log::write(format!("agent launched (pid {pid}) for viewer {peer}"));

    let Some(mut server) = pipe::accept(
        "agent",
        pipe::HOST_PIPE,
        sddl,
        cancel.clone(),
        Duration::from_secs(20),
    )
    .await
    else {
        return if cancel.is_cancelled() {
            Ok(())
        } else {
            Err("agent did not connect in time".to_string())
        };
    };

    match tokio::time::timeout(Duration::from_secs(10), read_line(&mut server)).await {
        Ok(Ok(hello)) => log::write(format!("agent hello: {hello}")),
        Ok(Err(err)) => return Err(format!("agent hello failed: {err}")),
        Err(_) => return Err("agent did not send a hello".to_string()),
    }

    let mut line = serde_json::to_vec(&start)
        .map_err(|err| format!("could not encode SessionStart: {err}"))?;
    line.push(b'\n');
    server
        .write_all(&line)
        .await
        .map_err(|err| format!("could not start the agent session: {err}"))?;

    log::write(format!(
        "proxying viewer {peer} to the agent ({})",
        if start.view_only { "view-only" } else { "interactive" }
    ));
    let (mut agent_read, mut agent_write) = tokio::io::split(server);
    let (mut viewer_read, mut viewer_write) = tokio::io::split(stream);
    let agent_to_viewer = tokio::io::copy(&mut agent_read, &mut viewer_write);
    let viewer_to_agent = tokio::io::copy(&mut viewer_read, &mut agent_write);

    tokio::select! {
        _ = cancel.cancelled() => {}
        _ = agent_to_viewer => {}
        _ = viewer_to_agent => {}
    }
    log::write(format!("agent session ended for {peer}"));
    Ok(())
}

fn launch(data_dir: &Path) -> Result<u32, String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("could not resolve the service path: {err}"))?
        .parent()
        .ok_or_else(|| "the service executable has no parent directory".to_string())?
        .join("rdesk-agent.exe");
    if !exe.exists() {
        return Err(format!("agent binary not found at {}", exe.display()));
    }
    let log_path = data_dir.join("logs").join("agent.log");

    if is_system() {
        launch_as_system(&exe, &log_path)
    } else {
        // --console development mode: run the agent as the developer account.
        let child = std::process::Command::new(&exe)
            .arg("--log")
            .arg(&log_path)
            .spawn()
            .map_err(|err| format!("could not start {}: {err}", exe.display()))?;
        Ok(child.id())
    }
}

fn is_system() -> bool {
    std::env::var("USERNAME")
        .map(|user| user.ends_with('$') || user.eq_ignore_ascii_case("SYSTEM"))
        .unwrap_or(false)
}

fn launch_as_system(exe: &Path, log_path: &Path) -> Result<u32, String> {
    unsafe {
        enable_privilege("SeAssignPrimaryTokenPrivilege");
        enable_privilege("SeIncreaseQuotaPrivilege");
        enable_privilege("SeTcbPrivilege");
        enable_privilege("SeDebugPrivilege");

        let session = WTSGetActiveConsoleSessionId();
        if session == u32::MAX {
            return Err("there is no active console session".to_string());
        }

        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) == 0 {
            return Err(format!(
                "OpenProcessToken: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut duplicated: HANDLE = null_mut();
        if DuplicateTokenEx(
            token,
            TOKEN_ALL_ACCESS,
            null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut duplicated,
        ) == 0
        {
            CloseHandle(token);
            return Err(format!(
                "DuplicateTokenEx: {}",
                std::io::Error::last_os_error()
            ));
        }
        if SetTokenInformation(
            duplicated,
            TokenSessionId,
            &session as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        ) == 0
        {
            CloseHandle(duplicated);
            CloseHandle(token);
            return Err(format!(
                "SetTokenInformation(TokenSessionId): {}",
                std::io::Error::last_os_error()
            ));
        }

        let command = format!(
            "\"{}\" --log \"{}\"",
            exe.display(),
            log_path.display()
        );
        let mut command: Vec<u16> = std::ffi::OsStr::new(&command)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        for desktop in ["winsta0\\default", "winsta0\\winlogon"] {
            let desktop = wide(desktop);
            let mut startup: STARTUPINFOW = zeroed();
            startup.cb = size_of::<STARTUPINFOW>() as u32;
            startup.lpDesktop = desktop.as_ptr() as *mut u16;
            let mut process: PROCESS_INFORMATION = zeroed();
            let created = CreateProcessAsUserW(
                duplicated,
                null(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
                null(),
                null(),
                &startup,
                &mut process,
            );
            if created != 0 {
                let pid = process.dwProcessId;
                CloseHandle(process.hThread);
                CloseHandle(process.hProcess);
                CloseHandle(duplicated);
                CloseHandle(token);
                return Ok(pid);
            }
            log::write(format!(
                "CreateProcessAsUser on '{}' failed: {}",
                String::from_utf16_lossy(&desktop[..desktop.len().saturating_sub(1)]),
                std::io::Error::last_os_error()
            ));
        }

        CloseHandle(duplicated);
        CloseHandle(token);
        Err("CreateProcessAsUser failed on every desktop".to_string())
    }
}

unsafe fn enable_privilege(name: &str) {
    let mut token: HANDLE = null_mut();
    if OpenProcessToken(
        GetCurrentProcess(),
        TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
        &mut token,
    ) == 0
    {
        return;
    }
    let name = wide(name);
    let mut luid: LUID = zeroed();
    if LookupPrivilegeValueW(null(), name.as_ptr(), &mut luid) == 0 {
        CloseHandle(token);
        return;
    }
    let mut privileges: TOKEN_PRIVILEGES = zeroed();
    privileges.PrivilegeCount = 1;
    privileges.Privileges[0] = LUID_AND_ATTRIBUTES {
        Luid: luid,
        Attributes: SE_PRIVILEGE_ENABLED,
    };
    AdjustTokenPrivileges(token, 0, &privileges, 0, null_mut(), null_mut());
    CloseHandle(token);
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
