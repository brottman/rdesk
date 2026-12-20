//! Windows desktop helpers shared by capture and the input worker.
//!
//! The secure desktop is reached by opening the current input desktop and
//! attaching the calling thread to it. The capture and input threads are
//! dedicated: they must not have windows or hooks of their own.

#[cfg(windows)]
pub use windows_sys::Win32::System::StationsAndDesktops::HDESK;

/// `DESKTOP_ALL_ACCESS`. The probe verified that this grants both capture and
/// `SendInput` on the Default and Winlogon desktops.
#[cfg(windows)]
pub const DESKTOP_ALL_ACCESS: u32 = 0x01FF;

#[cfg(windows)]
pub fn open_input_desktop() -> Option<(String, HDESK)> {
    use windows_sys::Win32::System::StationsAndDesktops::OpenInputDesktop;

    unsafe {
        let handle = OpenInputDesktop(0, 0, DESKTOP_ALL_ACCESS);
        if handle.is_null() {
            return None;
        }
        Some((desktop_name(handle), handle))
    }
}

#[cfg(windows)]
pub fn set_thread_desktop(handle: HDESK) -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::SetThreadDesktop;

    unsafe { SetThreadDesktop(handle) != 0 }
}

#[cfg(windows)]
pub fn close_desktop(handle: HDESK) {
    use windows_sys::Win32::System::StationsAndDesktops::CloseDesktop;

    if !handle.is_null() {
        unsafe {
            CloseDesktop(handle);
        }
    }
}

/// Name of the active input desktop, closing the probe handle.
#[cfg(windows)]
pub fn input_desktop_name() -> String {
    match open_input_desktop() {
        Some((name, handle)) => {
            close_desktop(handle);
            name
        }
        None => "unknown".to_string(),
    }
}

/// Non-Windows targets have no separate input desktop, so the helpers above
/// collapse to a single default desktop. The input worker is Windows-only, but
/// `InputState` still references these helpers while it compiles everywhere.
#[cfg(not(windows))]
pub type HDESK = *mut std::ffi::c_void;

#[cfg(not(windows))]
pub fn open_input_desktop() -> Option<(String, HDESK)> {
    None
}

#[cfg(not(windows))]
pub fn set_thread_desktop(_handle: HDESK) -> bool {
    false
}

#[cfg(not(windows))]
pub fn close_desktop(_handle: HDESK) {}

#[cfg(not(windows))]
pub fn input_desktop_name() -> String {
    "Default".to_string()
}

#[cfg(not(windows))]
pub fn desktop_name(_handle: HDESK) -> String {
    "Default".to_string()
}

#[cfg(windows)]
pub fn desktop_name(handle: HDESK) -> String {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows_sys::Win32::System::StationsAndDesktops::{GetUserObjectInformationW, UOI_NAME};

    let mut buffer = [0u16; 256];
    let mut needed = 0u32;
    let ok = unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            buffer.as_mut_ptr() as *mut c_void,
            (buffer.len() * size_of::<u16>()) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return "unknown".to_string();
    }
    let units = (needed as usize / size_of::<u16>()).saturating_sub(1);
    String::from_utf16_lossy(&buffer[..units])
}
