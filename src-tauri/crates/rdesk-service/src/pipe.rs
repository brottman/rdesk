use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::ptr::null_mut;
use std::time::Duration;

use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::log;

pub use rdesk_core::ipc::{HOST_PIPE, UI_PIPE, CONTROL_PIPE};

/// DACL for the service pipes: SYSTEM, Administrators, and the account running
/// this process. In service mode that last SID is SYSTEM, so the pipes are
/// effectively SYSTEM/Administrators only; `--console` adds the developer
/// account so the service can be exercised without elevation.
pub fn current_user_sddl() -> Result<String, String> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(format!(
                "OpenProcessToken: {}",
                std::io::Error::last_os_error()
            ));
        }

        let mut length = 0u32;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut length);
        if length == 0 {
            CloseHandle(token);
            return Err(format!(
                "GetTokenInformation length: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut buffer = vec![0u8; length as usize];
        if GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr() as *mut c_void,
            length,
            &mut length,
        ) == 0
        {
            CloseHandle(token);
            return Err(format!(
                "GetTokenInformation: {}",
                std::io::Error::last_os_error()
            ));
        }
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut sid_string: *mut u16 = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid_string) == 0 {
            CloseHandle(token);
            return Err(format!(
                "ConvertSidToStringSidW: {}",
                std::io::Error::last_os_error()
            ));
        }
        let sid = from_wide(sid_string);
        LocalFree(sid_string as *mut c_void);
        CloseHandle(token);

        Ok(format!(
            "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid})"
        ))
    }
}

/// DACL for the UI pipe: the same service/administrator access as the control
/// pipes, plus interactive users. The service starts before anyone logs in, so
/// it cannot know the console user's SID yet; `ui::serve` rejects clients from
/// any session other than the active console session.
pub fn ui_sddl() -> Result<String, String> {
    Ok(format!("{}(A;;GA;;;IU)", current_user_sddl()?))
}

/// Session id of the process at the other end of a connected pipe.
pub fn client_session(server: &NamedPipeServer) -> Option<u32> {
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientSessionId;

    let mut session = 0u32;
    let ok = unsafe { GetNamedPipeClientSessionId(server.as_raw_handle() as HANDLE, &mut session) };
    (ok != 0).then_some(session)
}

/// Waits up to `timeout` for an agent to connect, then returns the connected
/// pipe. Returns `None` on cancellation or timeout.
pub async fn accept(
    label: &'static str,
    pipe_name: &'static str,
    sddl: String,
    cancel: CancellationToken,
    timeout: Duration,
) -> Option<NamedPipeServer> {
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        let server = match unsafe { create(pipe_name, &sddl) } {
            Ok(server) => server,
            Err(err) => {
                log::write(format!("{label} pipe create failed: {err}"));
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => return None,
            result = tokio::time::timeout(timeout, server.connect()) => {
                match result {
                    Ok(Ok(())) => {
                        log::write(format!("{label} connected"));
                        return Some(server);
                    }
                    Ok(Err(err)) => {
                        log::write(format!("{label} connect failed: {err}"));
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                    Err(_) => {
                        log::write(format!("{label} did not connect within {timeout:?}"));
                        return None;
                    }
                }
            }
        }
    }
}

unsafe fn create(pipe_name: &str, sddl: &str) -> Result<NamedPipeServer, String> {
    let mut descriptor: *mut c_void = null_mut();
    let sddl = wide(sddl);
    if ConvertStringSecurityDescriptorToSecurityDescriptorW(
        sddl.as_ptr(),
        SDDL_REVISION_1,
        &mut descriptor,
        null_mut(),
    ) == 0
    {
        return Err(format!(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW: {}",
            std::io::Error::last_os_error()
        ));
    }

    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let name = wide(pipe_name);
    let handle = CreateNamedPipeW(
        name.as_ptr(),
        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
        PIPE_UNLIMITED_INSTANCES,
        64 * 1024,
        64 * 1024,
        0,
        &attributes,
    );
    LocalFree(descriptor);

    if handle == INVALID_HANDLE_VALUE {
        return Err(format!(
            "CreateNamedPipeW({pipe_name}): {}",
            std::io::Error::last_os_error()
        ));
    }

    match NamedPipeServer::from_raw_handle(handle as RawHandle) {
        Ok(server) => Ok(server),
        Err(err) => {
            CloseHandle(handle);
            Err(format!("from_raw_handle: {err}"))
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn from_wide(value: *const u16) -> String {
    if value.is_null() {
        return String::new();
    }
    let mut length = 0usize;
    while *value.add(length) != 0 {
        length += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(value, length))
}
