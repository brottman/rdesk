//! Secure attention sequence (Ctrl+Alt+Del) support.
//!
//! `SendInput` cannot generate SAS. Windows exposes `SendSAS` in `sas.dll`,
//! which only works from a service (or a process the machine policy permits)
//! running with the right privileges. The agent is SYSTEM in the console
//! session, so it can use this after the operator enables the policy.

/// Machine policy value for `SoftwareSASGeneration`.
///
/// 0 = disabled, 1 = services only, 2 = services and Ease of Access,
/// 3 = any application.
#[cfg(windows)]
pub fn policy() -> u32 {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
    };

    let subkey = wide("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System");
    let value = wide("SoftwareSASGeneration");
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut data as *mut u32 as *mut c_void,
            &mut size,
        )
    };
    if status == 0 {
        data
    } else {
        0
    }
}

#[cfg(not(windows))]
pub fn policy() -> u32 {
    0
}

/// Whether this process may generate SAS. The service agent is SYSTEM, so the
/// services-only policy (1) is enough.
pub fn allowed() -> bool {
    policy() >= 1
}

/// Sends Ctrl+Alt+Del. It is a no-op on non-Windows targets.
#[cfg(windows)]
pub fn send() -> Result<(), String> {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    type SendSas = unsafe extern "system" fn(i32);

    let library_name = wide("sas.dll");
    let proc_name = b"SendSAS\0";
    unsafe {
        let library = LoadLibraryW(library_name.as_ptr());
        if library.is_null() {
            return Err(format!(
                "Could not load sas.dll: {}",
                std::io::Error::last_os_error()
            ));
        }
        let Some(proc) = GetProcAddress(library, proc_name.as_ptr()) else {
            FreeLibrary(library);
            return Err("sas.dll does not export SendSAS".to_string());
        };
        let send: SendSas = std::mem::transmute(proc);
        // FALSE: AsUser is not needed; the agent runs as SYSTEM.
        send(0);
        FreeLibrary(library);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn send() -> Result<(), String> {
    Err("Ctrl+Alt+Del is only supported on Windows hosts".to_string())
}

#[cfg(windows)]
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_reader_returns_a_known_value() {
        // The policy may be absent on a developer machine; 0 is the default.
        assert!(policy() <= 3);
    }
}
