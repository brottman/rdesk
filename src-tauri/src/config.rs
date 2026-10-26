use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

use crate::util;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_HOST_PORT: u16 = 47100;
pub const DEFAULT_DISCOVERY_PORT: u16 = 47101;

/// Pre-rename application identifiers, newest first. Used only for a one-time
/// config migration.
const LEGACY_IDENTIFIERS: &[&str] = &["com.rottmandesk.desktop", "com.tauridesk.desktop"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub id: String,
    pub password: String,
    pub host_port: u16,
    pub discovery_port: u16,
    pub monitor_index: usize,
    pub allow_input: bool,
    pub auto_start: bool,
    pub viewer_preset: String,
    pub relay_url: String,
    pub relay_secret: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            id: util::generate_id(),
            password: util::generate_password(),
            host_port: DEFAULT_HOST_PORT,
            discovery_port: DEFAULT_DISCOVERY_PORT,
            monitor_index: 0,
            allow_input: true,
            auto_start: false,
            viewer_preset: "balanced".to_string(),
            relay_url: String::new(),
            relay_secret: String::new(),
        }
    }
}

impl Config {
    /// Stricter validation for user-initiated saves: a malformed relay URL is
    /// reported instead of being silently disabled.
    pub fn validate_for_save(self) -> Result<Self, String> {
        if !self.relay_url.trim().is_empty() {
            crate::engine::relay::normalize_base(&self.relay_url)?;
            if self.relay_secret.trim().len() < 16 {
                return Err(
                    "The relay secret must be at least 16 characters. Paste the value from the relay server."
                        .to_string(),
                );
            }
        }
        self.validate()
    }

    pub fn validate(mut self) -> Result<Self, String> {
        self.id = match util::normalize_id(&self.id) {
            Some(id) => id,
            None => util::generate_id(),
        };
        if self.password.len() < 6 || self.password.len() > 64 {
            self.password = util::generate_password();
        }
        if self.host_port < 1024 {
            self.host_port = DEFAULT_HOST_PORT;
        }
        if self.discovery_port < 1024 {
            self.discovery_port = DEFAULT_DISCOVERY_PORT;
        }
        if !matches!(
            self.viewer_preset.as_str(),
            "speed" | "balanced" | "quality"
        ) {
            self.viewer_preset = "balanced".to_string();
        }
        if self.monitor_index > 32 {
            self.monitor_index = 0;
        }
        self.relay_url = if self.relay_url.trim().is_empty() {
            String::new()
        } else {
            crate::engine::relay::normalize_base(&self.relay_url).unwrap_or_default()
        };
        self.relay_secret = self.relay_secret.trim().to_string();
        Ok(self)
    }
}

pub fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Could not resolve the app config directory: {e}"))?;
    Ok(dir.join("config.json"))
}

pub fn load(app: &AppHandle) -> Result<Config, String> {
    let path = config_path(app)?;
    migrate_legacy_config(&path);
    if !path.exists() {
        let config = Config::default().validate()?;
        save(app, &config)?;
        return Ok(config);
    }

    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    match serde_json::from_str::<Config>(&raw) {
        Ok(config) => {
            let config = config.validate()?;
            save(app, &config)?;
            Ok(config)
        }
        Err(err) => {
            let backup = path.with_file_name(format!(
                "config.corrupt.{}.json",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            ));
            let _ = fs::rename(&path, &backup);
            let config = Config::default().validate()?;
            save(app, &config)?;
            Err(format!(
                "The saved config was invalid ({err}). A fresh config was created and the old one was kept at {}.",
                backup.display()
            ))
        }
    }
}

pub fn save(app: &AppHandle, config: &Config) -> Result<(), String> {
    let path = config_path(app)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(config)
        .map_err(|e| format!("Could not serialize config: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// Copy settings and DPAPI-encrypted saved passwords from the pre-rename
/// application folder the first time the renamed app starts.
///
/// DPAPI here is current-user scoped with no additional entropy, so the
/// ciphertext remains valid in the new folder.
fn migrate_legacy_config(new_config_path: &Path) {
    if new_config_path.exists() {
        return;
    }
    let Some(new_dir) = new_config_path.parent() else {
        return;
    };
    let Some(base_dir) = new_dir.parent() else {
        return;
    };

    for identifier in LEGACY_IDENTIFIERS {
        let legacy_dir = base_dir.join(identifier);
        if legacy_dir == new_dir {
            continue;
        }

        let legacy_config = legacy_dir.join("config.json");
        let legacy_secrets = legacy_dir.join("saved_devices.json");
        if !legacy_config.exists() && !legacy_secrets.exists() {
            continue;
        }

        if fs::create_dir_all(new_dir).is_err() {
            return;
        }
        for name in ["config.json", "saved_devices.json"] {
            let source = legacy_dir.join(name);
            if source.exists() {
                let _ = fs::copy(&source, new_dir.join(name));
            }
        }
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_are_copied_once() {
        let base = std::env::temp_dir().join(format!("rdesk-migrate-{}", util::random_hex(6)));
        let current = base.join("com.rdesk.desktop");

        // Each pre-rename folder is migrated, newest first.
        for (index, identifier) in LEGACY_IDENTIFIERS.iter().enumerate() {
            let base = base.join(format!("case-{index}"));
            let expected = base.join("com.rdesk.desktop");
            let legacy = base.join(identifier);
            fs::create_dir_all(&legacy).unwrap();
            fs::write(legacy.join("config.json"), r#"{"id":"123456789"}"#).unwrap();
            fs::write(legacy.join("saved_devices.json"), r#"{"devices":[]}"#).unwrap();

            migrate_legacy_config(&expected.join("config.json"));
            assert_eq!(
                fs::read_to_string(expected.join("config.json")).unwrap(),
                r#"{"id":"123456789"}"#
            );
            assert!(expected.join("saved_devices.json").exists());
        }

        let legacy = base.join(LEGACY_IDENTIFIERS[0]);
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("config.json"), r#"{"id":"123456789"}"#).unwrap();

        migrate_legacy_config(&current.join("config.json"));
        assert_eq!(
            fs::read_to_string(current.join("config.json")).unwrap(),
            r#"{"id":"123456789"}"#
        );

        // An existing config for the renamed app is never overwritten.
        fs::write(current.join("config.json"), "current").unwrap();
        migrate_legacy_config(&current.join("config.json"));
        assert_eq!(
            fs::read_to_string(current.join("config.json")).unwrap(),
            "current"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
