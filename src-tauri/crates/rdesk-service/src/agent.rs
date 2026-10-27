use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::net::SocketAddr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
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

use rdesk_core::ipc::{read_line, SessionStart};
use rdesk_core::util;

use crate::config::ServiceConfig;
use crate::log;
use crate::pipe;
use crate::ui::UiHub;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Launches one agent per viewer session. The agent exits after a session; the
/// supervisor starts a fresh one. If no agent connects within the accept
/// timeout, it tries again.
pub async fn supervise(
    config: Arc<ServiceConfig>,
    data_dir: PathBuf,
    mut viewers: mpsc::Receiver<(TcpStream, SocketAddr)>,
    sddl: String,
    cancel: CancellationToken,
    hub: Arc<UiHub>,
) {
    loop {
        if cancel.is_cancelled() {
            break;
        }

        match launch(&data_dir) {
            Ok(pid) => log::write(format!("agent launched (pid {pid})")),
            Err(err) => {
                log::write(format!("agent launch failed: {err}; retrying"));
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        }

        let Some(mut server) = pipe::accept(
            "agent",
            pipe::HOST_PIPE,
            sddl.clone(),
            cancel.clone(),
            Duration::from_secs(20),
        )
        .await
        else {
            if cancel.is_cancelled() {
                break;
            }
            hub.update(|status| status.agent_connected = false);
            log::write("agent did not connect in time; relaunching");
            continue;
        };

        hub.update(|status| status.agent_connected = true);

        match tokio::time::timeout(Duration::from_secs(10), read_line(&mut server)).await {
            Ok(Ok(hello)) => log::write(format!("agent hello: {hello}")),
            Ok(Err(err)) => {
                hub.update(|status| status.agent_connected = false);
                log::write(format!("agent hello failed: {err}"));
                continue;
            }
            Err(_) => {
                hub.update(|status| status.agent_connected = false);
                log::write("agent did not send a hello");
                continue;
            }
        }

        let viewer = tokio::select! {
            _ = cancel.cancelled() => break,
            viewer = viewers.recv() => viewer,
        };
        let Some((stream, addr)) = viewer else {
            break;
        };
        hub.update(|status| {
            status.session_active = true;
            status.peer = Some(addr.to_string());
        });

        let start = SessionStart {
            id: config.id.clone(),
            password: config.password.clone(),
            hostname: util::hostname(),
            monitor: config.monitor_index,
            allow_input: config.allow_input,
            peer: addr.to_string(),
        };
        let mut line = match serde_json::to_vec(&start) {
            Ok(line) => line,
            Err(err) => {
                log::write(format!("could not encode SessionStart: {err}"));
                continue;
            }
        };
        line.push(b'\n');
        if let Err(err) = server.write_all(&line).await {
            hub.update(|status| {
                status.agent_connected = false;
                status.session_active = false;
                status.peer = None;
            });
            log::write(format!("could not start the agent session: {err}"));
            continue;
        }

        log::write(format!("proxying viewer {addr} to the agent"));
        let (mut agent_read, mut agent_write) = tokio::io::split(server);
        let (mut viewer_read, mut viewer_write) = stream.into_split();
        let agent_to_viewer = tokio::io::copy(&mut agent_read, &mut viewer_write);
        let viewer_to_agent = tokio::io::copy(&mut viewer_read, &mut agent_write);

        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = agent_to_viewer => {}
            _ = viewer_to_agent => {}
        }

        log::write("agent session ended");
        hub.update(|status| {
            status.agent_connected = false;
            status.session_active = false;
            status.peer = None;
        });
        tokio::time::sleep(Duration::from_millis(400)).await;
    }

    log::write("agent supervisor stopped");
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
