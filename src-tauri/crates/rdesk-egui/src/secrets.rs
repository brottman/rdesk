//! Saved remote-device passwords for the egui app.
//!
//! Uses the same on-disk format as the Tauri app (`saved_devices.json` in the
//! app config directory, encrypted with DPAPI on Windows and AES-256-GCM with
//! a per-user `secrets.key` elsewhere), so the two shells can share saved
//! machines while running side by side.

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use rdesk_core::util;

use crate::config::config_path;

const STORE_FILE: &str = "saved_devices.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedDevice {
    pub host_id: String,
    pub label: String,
    pub target: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredDevice {
    host_id: String,
    label: String,
    target: String,
    updated_at: u64,
    /// Base64-encoded DPAPI (Windows) or AES-GCM (other platforms)
    /// ciphertext. Never plaintext.
    secret: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    devices: Vec<StoredDevice>,
}

pub fn store_path() -> Result<PathBuf, String> {
    let config = config_path();
    let dir = config
        .parent()
        .ok_or_else(|| "Could not resolve the app config directory".to_string())?;
    Ok(dir.join(STORE_FILE))
}

pub fn list() -> Result<Vec<SavedDevice>, String> {
    list_at(&store_path()?)
}

pub fn save(
    host_id: &str,
    label: &str,
    target: &str,
    password: &str,
) -> Result<Vec<SavedDevice>, String> {
    save_at(&store_path()?, host_id, label, target, password)
}

pub fn get_password(host_id: &str) -> Result<Option<String>, String> {
    get_at(&store_path()?, host_id)
}

pub fn forget(host_id: &str) -> Result<Vec<SavedDevice>, String> {
    forget_at(&store_path()?, host_id)
}

fn list_at(path: &Path) -> Result<Vec<SavedDevice>, String> {
    Ok(load_store(path).devices.iter().map(to_saved).collect())
}

fn save_at(
    path: &Path,
    host_id: &str,
    label: &str,
    target: &str,
    password: &str,
) -> Result<Vec<SavedDevice>, String> {
    let host_id = host_id.trim();
    if host_id.is_empty() || host_id.len() > 128 {
        return Err("A saved password needs a valid remote device ID.".to_string());
    }
    if password.is_empty() || password.len() > 256 {
        return Err("The password is empty or too long to save.".to_string());
    }
    let label = util::sanitize_label(label, 64);
    let target = util::sanitize_target(target)
        .ok_or_else(|| "The saved device address is not valid.".to_string())?;
    let secret = protect(path, password)?;
    let mut store = load_store(path);
    store.devices.retain(|device| device.host_id != host_id);
    store.devices.push(StoredDevice {
        host_id: host_id.to_string(),
        label,
        target,
        updated_at: util::now_ms(),
        secret,
    });
    store
        .devices
        .sort_by_key(|device| std::cmp::Reverse(device.updated_at));
    write_store(path, &store)?;
    Ok(store.devices.iter().map(to_saved).collect())
}

fn get_at(path: &Path, host_id: &str) -> Result<Option<String>, String> {
    let Some(device) = load_store(path)
        .devices
        .into_iter()
        .find(|device| device.host_id == host_id)
    else {
        return Ok(None);
    };
    let bytes = BASE64
        .decode(device.secret.as_bytes())
        .map_err(|e| format!("The saved password record is damaged: {e}"))?;
    unprotect(path, &bytes).map(Some)
}

fn forget_at(path: &Path, host_id: &str) -> Result<Vec<SavedDevice>, String> {
    let mut store = load_store(path);
    store.devices.retain(|device| device.host_id != host_id);
    write_store(path, &store)?;
    Ok(store.devices.iter().map(to_saved).collect())
}

fn to_saved(device: &StoredDevice) -> SavedDevice {
    SavedDevice {
        host_id: device.host_id.clone(),
        label: device.label.clone(),
        target: device.target.clone(),
        updated_at: device.updated_at,
    }
}

fn load_store(path: &Path) -> Store {
    let Ok(raw) = fs::read_to_string(path) else {
        return Store::default();
    };
    match serde_json::from_str::<Store>(&raw) {
        Ok(store) => store,
        Err(_) => {
            let backup =
                path.with_file_name(format!("saved_devices.corrupt.{}.json", util::now_ms()));
            let _ = fs::rename(path, &backup);
            Store::default()
        }
    }
}

fn write_store(path: &Path, store: &Store) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(store)
        .map_err(|e| format!("Could not serialize saved devices: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

#[cfg(windows)]
fn protect(_path: &Path, plaintext: &str) -> Result<String, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut input = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptProtectData(
            &mut input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Windows DPAPI could not encrypt the password: {}",
            std::io::Error::last_os_error()
        ));
    }
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let encoded = BASE64.encode(bytes);
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(encoded)
}

#[cfg(windows)]
fn unprotect(_path: &Path, ciphertext: &[u8]) -> Result<String, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut input = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptUnprotectData(
            &mut input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "The saved password could not be decrypted for this Windows user: {}",
            std::io::Error::last_os_error()
        ));
    }
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let result = String::from_utf8(bytes.to_vec())
        .map_err(|_| "The saved password is not valid UTF-8".to_string());
    unsafe {
        LocalFree(output.pbData as _);
    }
    result
}

#[cfg(not(windows))]
fn protect(store: &Path, plaintext: &str) -> Result<String, String> {
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes256Gcm, Nonce};
    use rand::RngCore;

    let key = load_key(store)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| "could not initialize the saved-password cipher".to_string())?;
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), plaintext.as_bytes())
        .map_err(|_| "could not encrypt the saved password".to_string())?;
    let mut sealed = Vec::with_capacity(nonce.len() + ciphertext.len());
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&ciphertext);
    Ok(BASE64.encode(sealed))
}

#[cfg(not(windows))]
fn unprotect(store: &Path, sealed: &[u8]) -> Result<String, String> {
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes256Gcm, Nonce};

    if sealed.len() < 12 {
        return Err("The saved password record is damaged.".to_string());
    }
    let key = load_key(store)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| "could not initialize the saved-password cipher".to_string())?;
    let (nonce, ciphertext) = sealed.split_at(12);
    let plaintext = cipher
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| "The saved password could not be decrypted on this machine.".to_string())?;
    String::from_utf8(plaintext).map_err(|_| "The saved password is not valid UTF-8.".to_string())
}

/// Per-user key for saved passwords on platforms without DPAPI. The key lives
/// next to the encrypted records with owner-only permissions, so the passwords
/// are not readable from a copied JSON file alone.
#[cfg(not(windows))]
fn load_key(store: &Path) -> Result<[u8; 32], String> {
    use rand::RngCore;

    let path = store.with_file_name("secrets.key");
    if let Ok(bytes) = fs::read(&path) {
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
    }

    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(&key)
                .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
            Ok(key)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let bytes =
                fs::read(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
            if bytes.len() != 32 {
                return Err(format!("{} is not a valid key file", path.display()));
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            Ok(key)
        }
        Err(err) => Err(format!("Could not create {}: {err}", path.display())),
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rdesk-egui-secrets-{tag}-{}", util::random_hex(6)));
        fs::create_dir_all(&dir).expect("temp dir");
        dir.join(STORE_FILE)
    }

    #[test]
    fn saved_passwords_encrypt_roundtrip_and_forget() {
        let path = temp_path("save");
        let secret = "test-password"; // ggignore
        let devices =
            save_at(&path, "123456789", "Lab PC", "relay:123456789", secret).expect("save");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].host_id, "123456789");
        assert_eq!(devices[0].label, "Lab PC");

        let raw = fs::read_to_string(&path).expect("store");
        assert!(!raw.contains(secret));
        assert!(raw.contains("\"secret\""));
        assert!(path.with_file_name("secrets.key").exists());

        assert_eq!(
            get_at(&path, "123456789").expect("get").as_deref(),
            Some(secret)
        );
        assert!(forget_at(&path, "123456789").expect("forget").is_empty());
        assert_eq!(get_at(&path, "123456789").expect("missing"), None);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn saving_same_host_replaces_record_and_sorts_newest_first() {
        let path = temp_path("update");
        save_at(&path, "123456789", "Lab", "relay:123456789", "first").expect("save");
        let devices =
            save_at(&path, "123456789", "Lab 2", "relay:123456789", "second").expect("save");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].label, "Lab 2");
        assert_eq!(
            get_at(&path, "123456789").expect("get").as_deref(),
            Some("second")
        );

        std::thread::sleep(std::time::Duration::from_millis(3));
        save_at(&path, "987654321", "Other", "192.168.1.20:47100", "third").expect("save");
        let listed = list_at(&path).expect("list");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].host_id, "987654321");
        assert!(save_at(&path, "", "Bad", "1.2.3.4:47100", "pw").is_err());
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
}
