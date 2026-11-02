use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

use crate::util;

const STORE_FILE: &str = "saved_devices.json";
const LOGIN_FILE: &str = "login_credentials.json";

#[derive(Debug, Clone, Serialize)]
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

/// Windows sign-in credentials the viewer can type into the remote host. They
/// are stored separately from the rDesk host password so saving one does not
/// imply saving the other.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLogin {
    pub username: String,
    pub password: String,
}

/// Non-secret metadata for Settings, so saved sign-ins can be listed and
/// forgotten without decrypting any account or password.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedLogin {
    pub host_id: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredLogin {
    host_id: String,
    updated_at: u64,
    /// Base64-encoded DPAPI/AES-GCM ciphertext holding the account and
    /// password. Neither value is written in plaintext.
    secret: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct LoginSecret {
    username: String,
    password: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LoginStore {
    #[serde(default)]
    logins: Vec<StoredLogin>,
}

pub fn store_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Could not resolve the app config directory: {e}"))?;
    Ok(dir.join(STORE_FILE))
}

pub fn list(app: &AppHandle) -> Result<Vec<SavedDevice>, String> {
    list_at(&store_path(app)?)
}

pub fn save(
    app: &AppHandle,
    host_id: &str,
    label: &str,
    target: &str,
    password: &str,
) -> Result<Vec<SavedDevice>, String> {
    save_at(&store_path(app)?, host_id, label, target, password)
}

pub fn get_password(app: &AppHandle, host_id: &str) -> Result<Option<String>, String> {
    get_at(&store_path(app)?, host_id)
}

pub fn forget(app: &AppHandle, host_id: &str) -> Result<Vec<SavedDevice>, String> {
    forget_at(&store_path(app)?, host_id)
}

pub fn list_logins(app: &AppHandle) -> Result<Vec<SavedLogin>, String> {
    Ok(list_logins_at(&login_path(app)?))
}

pub fn get_login(app: &AppHandle, host_id: &str) -> Result<Option<DeviceLogin>, String> {
    let path = login_path(app)?;
    get_login_at(&path, host_id)
}

pub fn save_login(
    app: &AppHandle,
    host_id: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    let path = login_path(app)?;
    save_login_at(&path, host_id, username, password)
}

pub fn forget_login(app: &AppHandle, host_id: &str) -> Result<(), String> {
    let path = login_path(app)?;
    forget_login_at(&path, host_id)
}

fn login_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Could not resolve the app config directory: {e}"))?;
    Ok(dir.join(LOGIN_FILE))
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
        .sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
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

fn list_logins_at(path: &Path) -> Vec<SavedLogin> {
    load_login_store(path)
        .logins
        .into_iter()
        .map(|login| SavedLogin {
            host_id: login.host_id,
            updated_at: login.updated_at,
        })
        .collect()
}

fn get_login_at(path: &Path, host_id: &str) -> Result<Option<DeviceLogin>, String> {
    let Some(login) = load_login_store(path)
        .logins
        .into_iter()
        .find(|login| login.host_id == host_id)
    else {
        return Ok(None);
    };
    let bytes = BASE64
        .decode(login.secret.as_bytes())
        .map_err(|e| format!("The saved sign-in record is damaged: {e}"))?;
    let plaintext = unprotect(path, &bytes)?;
    let secret: LoginSecret = serde_json::from_str(&plaintext)
        .map_err(|e| format!("The saved sign-in record is damaged: {e}"))?;
    Ok(Some(DeviceLogin {
        username: secret.username,
        password: secret.password,
    }))
}

fn save_login_at(
    path: &Path,
    host_id: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    let host_id = host_id.trim();
    if host_id.is_empty() || host_id.len() > 128 {
        return Err("A saved sign-in needs a valid remote device ID.".to_string());
    }
    let username: String = username
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect();
    let username = username.trim().to_string();
    if password.is_empty() || password.len() > 256 {
        return Err("The Windows password is empty or too long to save.".to_string());
    }
    let plaintext = serde_json::to_string(&LoginSecret {
        username,
        password: password.to_string(),
    })
    .map_err(|e| format!("Could not encode the saved sign-in: {e}"))?;
    let secret = protect(path, &plaintext)?;
    let mut store = load_login_store(path);
    store.logins.retain(|login| login.host_id != host_id);
    store.logins.push(StoredLogin {
        host_id: host_id.to_string(),
        updated_at: util::now_ms(),
        secret,
    });
    store
        .logins
        .sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    write_login_store(path, &store)
}

fn forget_login_at(path: &Path, host_id: &str) -> Result<(), String> {
    let mut store = load_login_store(path);
    store.logins.retain(|login| login.host_id != host_id);
    write_login_store(path, &store)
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
            let backup = path.with_file_name(format!(
                "saved_devices.corrupt.{}.json",
                util::now_ms()
            ));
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

fn load_login_store(path: &Path) -> LoginStore {
    let Ok(raw) = fs::read_to_string(path) else {
        return LoginStore::default();
    };
    match serde_json::from_str::<LoginStore>(&raw) {
        Ok(store) => store,
        Err(_) => {
            let backup = path.with_file_name(format!(
                "login_credentials.corrupt.{}.json",
                util::now_ms()
            ));
            let _ = fs::rename(path, &backup);
            LoginStore::default()
        }
    }
}

fn write_login_store(path: &Path, store: &LoginStore) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(store)
        .map_err(|e| format!("Could not serialize saved sign-ins: {e}"))?;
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
    String::from_utf8(plaintext)
        .map_err(|_| "The saved password is not valid UTF-8.".to_string())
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
            let bytes = fs::read(&path)
                .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    // Throwaway fixtures for the DPAPI round-trip tests below -- not real
    // credentials. Tagged so secret scanners skip them.
    const TEST_HOST_SECRET: &str = "s3cret-password"; // ggignore
    const TEST_LOGIN_USER: &str = "CORP\\alice"; // ggignore
    const TEST_LOGIN_PASSWORD: &str = "windows-pw"; // ggignore

    #[test]
    fn dpapi_store_roundtrip_never_writes_plaintext() {
        let dir = std::env::temp_dir().join(format!("rdesk-secrets-{}", util::random_hex(6)));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(STORE_FILE);

        let devices = save_at(
            &path,
            "123456789",
            "Lab PC",
            "192.168.1.20:47100",
            TEST_HOST_SECRET,
        )
        .expect("save");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].host_id, "123456789");

        let raw = fs::read_to_string(&path).expect("store");
        assert!(!raw.contains(TEST_HOST_SECRET));
        assert!(raw.contains("\"secret\""));

        assert_eq!(
            get_at(&path, "123456789").expect("get").as_deref(),
            Some(TEST_HOST_SECRET)
        );
        assert!(forget_at(&path, "123456789").expect("forget").is_empty());
        assert_eq!(get_at(&path, "123456789").expect("missing"), None);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn windows_login_is_dpapi_encrypted_and_keyed_by_host() {
        let dir = std::env::temp_dir().join(format!("rdesk-login-{}", util::random_hex(6)));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(LOGIN_FILE);

        save_login_at(&path, "123456789", TEST_LOGIN_USER, TEST_LOGIN_PASSWORD).expect("save");
        let raw = fs::read_to_string(&path).expect("store");
        assert!(!raw.contains(TEST_LOGIN_PASSWORD));
        assert!(!raw.contains("alice"));

        let login = get_login_at(&path, "123456789").expect("get").expect("present");
        assert_eq!(login.username, TEST_LOGIN_USER);
        assert_eq!(login.password, TEST_LOGIN_PASSWORD);
        assert_eq!(get_login_at(&path, "987654321").expect("missing"), None);
        let listed = list_logins_at(&path);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].host_id, "123456789");

        forget_login_at(&path, "123456789").expect("forget");
        assert_eq!(get_login_at(&path, "123456789").expect("gone"), None);

        let _ = fs::remove_dir_all(dir);
    }
}
