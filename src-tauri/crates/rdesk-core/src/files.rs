//! Remote file browsing and transfer helpers.
//!
//! The host process runs in the interactive session, so these paths are the
//! same ones the remote user sees. Paths are UTF-8 strings on the wire.

use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::protocol::FileEntry;

/// Legacy upload/download payload size before base64 encoding.
pub const CHUNK: usize = 256 * 1024;
/// Negotiated v3 transfer payload size before base64 encoding.
pub const CHUNK_V3: usize = 1024 * 1024;

/// Default directory shown when the viewer has not picked one yet.
pub fn home() -> String {
    #[cfg(windows)]
    {
        r"C:\Users".to_string()
    }
    #[cfg(not(windows))]
    {
        std::env::var("HOME").unwrap_or_else(|_| "/".to_string())
    }
}

/// Roots offered in the viewer's location bar. Windows lists mounted drive
/// letters; other platforms expose the filesystem root.
pub fn drives() -> Vec<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
        let mask = unsafe { GetLogicalDrives() };
        (0..26u32)
            .filter(|index| mask & (1 << index) != 0)
            .map(|index| format!("{}:\\", (b'A' + index as u8) as char))
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".to_string()]
    }
}

pub fn normalize(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        home()
    } else {
        path.to_string()
    }
}

pub fn join(dir: &str, name: &str) -> String {
    Path::new(dir).join(name).to_string_lossy().to_string()
}

/// Reads one directory. Directories sort before files, both case-insensitively.
pub async fn list(path: &str) -> (String, Vec<FileEntry>, String) {
    let path = normalize(path);
    let mut entries = Vec::new();
    let mut reader = match tokio::fs::read_dir(&path).await {
        Ok(reader) => reader,
        Err(err) => {
            let message = format!("Could not open {path}: {err}");
            return (path, entries, message);
        }
    };
    while let Ok(Some(entry)) = reader.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        let full = entry.path().to_string_lossy().to_string();
        let meta = entry.metadata().await.ok();
        let is_dir = meta.as_ref().map(|meta| meta.is_dir()).unwrap_or(false);
        let size = meta.as_ref().map(|meta| meta.len()).unwrap_or(0);
        let modified_ms = meta
            .as_ref()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        entries.push(FileEntry {
            name,
            path: full,
            is_dir,
            size,
            modified_ms,
        });
        if entries.len() >= 5000 {
            break;
        }
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    (path, entries, String::new())
}

pub async fn mkdir(path: &str) -> Result<(), String> {
    tokio::fs::create_dir_all(path)
        .await
        .map_err(|err| format!("Could not create {path}: {err}"))
}

pub async fn delete(path: &str) -> Result<(), String> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|err| format!("Could not inspect {path}: {err}"))?;
    if meta.is_dir() {
        tokio::fs::remove_dir_all(path)
            .await
            .map_err(|err| format!("Could not delete {path}: {err}"))
    } else {
        tokio::fs::remove_file(path)
            .await
            .map_err(|err| format!("Could not delete {path}: {err}"))
    }
}

pub async fn rename(from: &str, to: &str) -> Result<(), String> {
    tokio::fs::rename(from, to)
        .await
        .map_err(|err| format!("Could not rename {from}: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lists_the_default_home() {
        let (_, entries, error) = list("").await;
        assert!(error.is_empty(), "{error}");
        assert!(!entries.is_empty());
    }

    #[tokio::test]
    async fn creates_and_deletes_a_directory() {
        let path = std::env::temp_dir().join(format!("rdesk-files-{}", std::process::id()));
        let path = path.to_string_lossy().to_string();
        let _ = delete(&path).await;
        mkdir(&path).await.expect("mkdir");
        assert!(tokio::fs::metadata(&path).await.is_ok());
        delete(&path).await.expect("delete");
        assert!(tokio::fs::metadata(&path).await.is_err());
    }
}
