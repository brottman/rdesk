use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::slice;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN,
    CRYPT_INTEGER_BLOB,
};

use crate::log;
use rdesk_core::ipc::UiConfig;
use rdesk_core::util;

const CONFIG_FILE: &str = "config.json";
const LEGACY_APP_DIR: &str = "com.rdesk.desktop";

fn default_true() -> bool {
    true
}

/// Plaintext host settings held by the service while it runs.
#[allow(dead_code)] // password/relay_secret are consumed by the agent wiring in M2
pub struct ServiceConfig {
    pub id: String,
    pub password: String,
    pub master_password: String,
    pub host_port: u16,
    pub discovery_port: u16,
    pub monitor_index: usize,
    pub allow_input: bool,
    pub allow_multiple_viewers: bool,
    pub relay_url: String,
    pub relay_secret: String,
    pub auto_start: bool,
    pub auto_update: bool,
}

/// On-disk form. The password and relay secret are base64 of a machine-scope
/// DPAPI blob, so only SYSTEM (or an administrator who can impersonate it) can
/// recover them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredConfig {
    id: String,
    password_dpapi: String,
    master_password_dpapi: String,
    host_port: u16,
    discovery_port: u16,
    monitor_index: usize,
    allow_input: bool,
    #[serde(default = "default_true")]
    allow_multiple_viewers: bool,
    relay_url: String,
    relay_secret_dpapi: String,
    /// The compiled-in relay settings have been offered to this config once.
    relay_seeded: bool,
    auto_start: bool,
    auto_update: bool,
    /// SHA-256 hex of the baked master password that was last applied. Lets a
    /// rebuilt person install with a different baked password take effect,
    /// while the user's host password and hidden master changes via
    /// Ctrl+Shift+Alt+M survive service restarts.
    master_password_seed: String,
}

impl Default for StoredConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            password_dpapi: String::new(),
            master_password_dpapi: String::new(),
            host_port: 47100,
            discovery_port: 47101,
            monitor_index: 0,
            allow_input: true,
            allow_multiple_viewers: true,
            relay_url: String::new(),
            relay_secret_dpapi: String::new(),
            relay_seeded: false,
            auto_start: true,
            // Updates are manual only; the service applies one when the UI,
            // tray, or a viewer explicitly requests it.
            auto_update: false,
            master_password_seed: String::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LegacyConfig {
    id: String,
    password: String,
    host_port: u16,
    discovery_port: u16,
    monitor_index: usize,
    allow_input: bool,
    relay_url: String,
    relay_secret: String,
}

pub fn load_or_create(data_dir: &Path) -> Result<ServiceConfig, String> {
    fs::create_dir_all(data_dir)
        .map_err(|err| format!("Could not create {}: {err}", data_dir.display()))?;
    let path = data_dir.join(CONFIG_FILE);

    let mut stored = if path.exists() {
        match read_stored(&path) {
            Ok(stored) => stored,
            Err(err) => {
                log::write(format!(
                    "config {} is unreadable ({err}); starting a new one",
                    path.display()
                ));
                let backup = data_dir.join(format!(
                    "config.corrupt.{}.json",
                    util::now_ms()
                ));
                let _ = fs::rename(&path, &backup);
                new_stored()?
            }
        }
    } else {
        match legacy_config() {
            Some(legacy) => {
                log::write("importing the per-user host settings from AppData");
                from_legacy(legacy)?
            }
            None => new_stored()?,
        }
    };

    if stored.id.trim().is_empty() {
        stored.id = util::generate_id();
    }
    // A relay compiled into this build (RDESK_RELAY_URL/RDESK_RELAY_SECRET at
    // build time) fills in hosts that have no relay yet. This is a default,
    // not an override: an existing relay_url in the saved config always wins.
    // Checking relay_url instead of a one-time flag matters for reinstalling a
    // baked build over a config written by an older generic build.
    if stored.relay_url.trim().is_empty() {
        if let Some((url, secret)) = rdesk_core::baked_relay() {
            stored.relay_url = url.to_string();
            stored.relay_secret_dpapi = protect(secret)?;
            stored.relay_seeded = true;
            log::write(format!("applied built-in relay {url}"));
        }
    }
    // A master password baked into a person build becomes the hidden system
    // master password. The seed records which baked value was applied, so
    // rebuilding with a new password updates it, while the user's own host
    // password survives service restarts.
    if let Some(baked_password) = rdesk_core::baked_master_password() {
        let seed = sha256_hex(baked_password);
        if stored.master_password_seed != seed {
            // Older builds stored the baked master in the host password slot.
            // Move it to the hidden slot and give the user a fresh host password.
            if stored.master_password_dpapi.is_empty() {
                let old_host = unprotect(&stored.password_dpapi).unwrap_or_default();
                if old_host.as_str() == baked_password {
                    stored.password_dpapi = protect(&util::generate_password())?;
                }
            }
            stored.master_password_dpapi = protect(baked_password)?;
            stored.master_password_seed = seed;
            log::write("applied built-in master password");
        }
    }
    if stored.password_dpapi.is_empty() {
        stored.password_dpapi = protect(&util::generate_password())?;
    }
    if stored.host_port < 1024 {
        stored.host_port = 47100;
    }
    if stored.discovery_port < 1024 {
        stored.discovery_port = 47101;
    }
    if stored.monitor_index > 32 {
        stored.monitor_index = 0;
    }
    // Remote input is always allowed for the primary viewer; view-only is a
    // viewer-side mode, not a stored host setting.
    stored.allow_input = true;
    // Updates are manual only for now, even for configs written by older
    // service versions that had automatic updates enabled.
    stored.auto_update = false;

    write_stored(data_dir, &stored)?;

    let password = unprotect(&stored.password_dpapi).unwrap_or_else(|err| {
        log::write(format!("could not decrypt the host password: {err}"));
        String::new()
    });
    let master_password = if stored.master_password_dpapi.is_empty() {
        String::new()
    } else {
        unprotect(&stored.master_password_dpapi).unwrap_or_else(|err| {
            log::write(format!("could not decrypt the master password: {err}"));
            String::new()
        })
    };
    let relay_secret = unprotect(&stored.relay_secret_dpapi).unwrap_or_else(|err| {
        log::write(format!("could not decrypt the relay secret: {err}"));
        String::new()
    });

    Ok(ServiceConfig {
        id: stored.id,
        password,
        master_password,
        host_port: stored.host_port,
        discovery_port: stored.discovery_port,
        monitor_index: stored.monitor_index,
        allow_input: stored.allow_input,
        allow_multiple_viewers: stored.allow_multiple_viewers,
        relay_url: stored.relay_url,
        relay_secret,
        auto_start: stored.auto_start,
        auto_update: stored.auto_update,
    })
}

/// Re-encrypts and persists a new host password. New sessions pick it up from
/// the UI hub, so no service restart is needed.
pub fn set_password(data_dir: &Path, password: &str) -> Result<(), String> {
    let path = data_dir.join(CONFIG_FILE);
    let mut stored = read_stored(&path)?;
    stored.password_dpapi = protect(password)?;
    write_stored(data_dir, &stored)
}

/// Re-encrypts and persists the hidden system master password. The user-facing
/// host password is stored separately and is not changed here.
pub fn set_master_password(data_dir: &Path, password: &str) -> Result<(), String> {
    let path = data_dir.join(CONFIG_FILE);
    let mut stored = read_stored(&path)?;
    stored.master_password_dpapi = protect(password)?;
    write_stored(data_dir, &stored)
}

/// Persists the full host configuration sent by the settings UI. The service
/// decides separately whether the changed fields need a restart.
pub fn save(data_dir: &Path, config: &UiConfig) -> Result<(), String> {
    let path = data_dir.join(CONFIG_FILE);
    let mut stored = read_stored(&path)?;
    stored.id = config.id.clone();
    stored.password_dpapi = protect(&config.password)?;
    stored.host_port = config.host_port;
    stored.discovery_port = config.discovery_port;
    stored.monitor_index = config.monitor_index;
    stored.allow_input = true;
    stored.allow_multiple_viewers = config.allow_multiple_viewers;
    stored.relay_url = config.relay_url.clone();
    stored.relay_secret_dpapi = protect(&config.relay_secret)?;
    stored.auto_update = config.auto_update;
    write_stored(data_dir, &stored)
}

fn read_stored(path: &Path) -> Result<StoredConfig, String> {
    let raw = fs::read_to_string(path).map_err(|err| format!("read: {err}"))?;
    serde_json::from_str(&raw).map_err(|err| format!("parse: {err}"))
}

fn write_stored(data_dir: &Path, stored: &StoredConfig) -> Result<(), String> {
    let raw = serde_json::to_string_pretty(stored)
        .map_err(|err| format!("could not serialize the config: {err}"))?;
    let path = data_dir.join(CONFIG_FILE);
    fs::write(&path, raw).map_err(|err| format!("could not write {}: {err}", path.display()))
}

fn new_stored() -> Result<StoredConfig, String> {
    Ok(StoredConfig {
        id: util::generate_id(),
        password_dpapi: protect(&util::generate_password())?,
        master_password_dpapi: String::new(),
        ..StoredConfig::default()
    })
}

fn from_legacy(legacy: LegacyConfig) -> Result<StoredConfig, String> {
    let password = if legacy.password.len() < 6 || legacy.password.len() > 64 {
        util::generate_password()
    } else {
        legacy.password
    };
    Ok(StoredConfig {
        id: if legacy.id.trim().is_empty() {
            util::generate_id()
        } else {
            legacy.id
        },
        password_dpapi: protect(&password)?,
        master_password_dpapi: String::new(),
        host_port: legacy.host_port,
        discovery_port: legacy.discovery_port,
        monitor_index: legacy.monitor_index,
        allow_input: true,
        allow_multiple_viewers: true,
        relay_url: legacy.relay_url,
        relay_secret_dpapi: protect(&legacy.relay_secret)?,
        relay_seeded: false,
        auto_start: true,
        auto_update: false,
        master_password_seed: String::new(),
    })
}

fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn legacy_config() -> Option<LegacyConfig> {
    let appdata = std::env::var("APPDATA").ok()?;
    let path = PathBuf::from(appdata).join(LEGACY_APP_DIR).join(CONFIG_FILE);
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn protect(value: &str) -> Result<String, String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    let mut input = CRYPT_INTEGER_BLOB {
        cbData: value.len() as u32,
        pbData: value.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptProtectData(
            &mut input,
            null(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN | CRYPTPROTECT_LOCAL_MACHINE,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Windows DPAPI could not encrypt the value: {}",
            std::io::Error::last_os_error()
        ));
    }
    let bytes = unsafe { slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let encoded = BASE64.encode(bytes);
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(encoded)
}

fn unprotect(encoded: &str) -> Result<String, String> {
    if encoded.is_empty() {
        return Ok(String::new());
    }
    let bytes = BASE64
        .decode(encoded.as_bytes())
        .map_err(|err| format!("invalid base64: {err}"))?;
    let mut input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptUnprotectData(
            &mut input,
            null_mut(),
            null(),
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN | CRYPTPROTECT_LOCAL_MACHINE,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Windows DPAPI could not decrypt the value: {}",
            std::io::Error::last_os_error()
        ));
    }
    let bytes = unsafe { slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let value = String::from_utf8(bytes.to_vec())
        .map_err(|_| "the decrypted value is not valid UTF-8".to_string());
    unsafe {
        LocalFree(output.pbData as _);
    }
    value
}
