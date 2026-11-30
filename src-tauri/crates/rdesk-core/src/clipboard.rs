//! Unicode text clipboard access for the remote session.
//!
//! The host runs in the interactive session, so the Windows clipboard it opens
//! here is the same one the remote user sees. Only plain text is synced; images
//! and file lists are left alone.

/// Largest text block accepted from a peer, in UTF-8 bytes.
pub const MAX_TEXT: usize = 512 * 1024;

#[cfg(windows)]
pub fn get() -> Option<String> {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    for _ in 0..4 {
        if unsafe { OpenClipboard(None) }.is_err() {
            std::thread::sleep(std::time::Duration::from_millis(10));
            continue;
        }
        let text = unsafe {
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok();
            handle.and_then(|handle: HANDLE| {
                let source = GlobalLock(HGLOBAL(handle.0)) as *const u16;
                if source.is_null() {
                    return None;
                }
                let mut length = 0usize;
                while *source.add(length) != 0 {
                    length += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(source, length));
                let _ = GlobalUnlock(HGLOBAL(handle.0));
                Some(text)
            })
        };
        let _ = unsafe { CloseClipboard() };
        return text;
    }
    None
}

#[cfg(windows)]
pub fn set(text: &str) -> Result<(), String> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    if text.len() > MAX_TEXT {
        return Err("clipboard text is too large".to_string());
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();

    unsafe { OpenClipboard(None) }.map_err(|err| format!("could not open the clipboard: {err}"))?;
    let result = unsafe {
        (|| -> Result<(), String> {
            EmptyClipboard().map_err(|err| format!("could not clear the clipboard: {err}"))?;
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes)
                .map_err(|err| format!("could not allocate clipboard memory: {err}"))?;
            let target = GlobalLock(handle) as *mut u16;
            if target.is_null() {
                return Err("could not lock clipboard memory".to_string());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
            let _ = GlobalUnlock(handle);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(handle.0)))
                .map(|_| ())
                .map_err(|err| format!("could not set the clipboard: {err}"))
        })()
    };
    let _ = unsafe { CloseClipboard() };
    result
}

/// Android and iOS have no `arboard` backend. The viewer still runs there, so
/// clipboard sync reports "unavailable" instead of failing to build. A mobile
/// build of the *host* is not supported anyway (capture and input are
/// desktop-only), so nothing here can silently drop remote clipboard traffic.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn get() -> Option<String> {
    None
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn set(_text: &str) -> Result<(), String> {
    Err("Clipboard sync is not available on this platform".to_string())
}

#[cfg(not(any(windows, target_os = "android", target_os = "ios")))]
pub fn get() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        return with_linux_clipboard(|clipboard| Ok(clipboard.get_text().ok()))
            .ok()
            .flatten();
    }
    #[cfg(not(target_os = "linux"))]
    {
        arboard::Clipboard::new()
            .ok()
            .and_then(|mut clipboard| clipboard.get_text().ok())
    }
}

#[cfg(not(any(windows, target_os = "android", target_os = "ios")))]
pub fn set(text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT {
        return Err("clipboard text is too large".to_string());
    }
    #[cfg(target_os = "linux")]
    {
        return with_linux_clipboard(|clipboard| {
            clipboard
                .set_text(text.to_string())
                .map_err(|err| err.to_string())
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut clipboard = arboard::Clipboard::new()
            .map_err(|err| format!("could not open the clipboard: {err}"))?;
        clipboard
            .set_text(text)
            .map_err(|err| format!("could not set the clipboard: {err}"))
    }
}

#[cfg(target_os = "linux")]
static LINUX_CLIPBOARD: std::sync::Mutex<Option<arboard::Clipboard>> =
    std::sync::Mutex::new(None);

/// Runs one clipboard operation on a long-lived handle. Wayland and X11 make
/// the setting process responsible for serving the data, so dropping the
/// handle immediately after `set_text` can make the copied text disappear.
#[cfg(target_os = "linux")]
fn with_linux_clipboard<R>(
    action: impl FnOnce(&mut arboard::Clipboard) -> Result<R, String>,
) -> Result<R, String> {
    let mut guard = LINUX_CLIPBOARD
        .lock()
        .map_err(|_| "The system clipboard is unavailable".to_string())?;
    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new().map_err(|err| err.to_string())?);
    }
    action(guard.as_mut().expect("clipboard initialized"))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        let previous = get();
        let text = format!("rdesk clipboard test {}", std::process::id());
        set(&text).expect("set clipboard");
        assert_eq!(get().as_deref(), Some(text.as_str()));
        if let Some(previous) = previous {
            let _ = set(&previous);
        }
    }
}
