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
    pub allow_multiple_viewers: bool,
    pub auto_start: bool,
    /// Desktop only: closing the window hides it to the tray instead of
    /// quitting the UI. Unused on mobile, where there is no tray.
    pub minimize_to_tray: bool,
    /// Whether the first-run master-password prompt has been answered
    /// (set a deliberate password, or explicitly kept the generated one).
    /// UI-local only, like `minimize_to_tray`; the service never stores it.
    pub master_password_set: bool,
    /// Manual updates only; retained for config compatibility.
    pub auto_update: bool,
    pub viewer_preset: String,
    pub relay_url: String,
    pub relay_secret: String,
    /// Records that the relay settings compiled into this build have already
    /// been offered to this config. It keeps an intentional "clear the relay"
    /// from being undone on the next launch.
    #[serde(default = "relay_unseeded")]
    pub relay_defaults_applied: bool,
}

/// Missing configs (and configs from older builds) start unseeded so they can
/// pick up the relay compiled into the current build.
fn relay_unseeded() -> bool {
    false
}

impl Default for Config {
    fn default() -> Self {
        let (relay_url, relay_secret) = match rdesk_core::baked_relay() {
            Some((url, secret)) => (url.to_string(), secret.to_string()),
            None => (String::new(), String::new()),
        };
        let baked_master = rdesk_core::baked_master_password();
        Self {
            id: util::generate_id(),
            password: baked_master
                .map(str::to_string)
                .unwrap_or_else(util::generate_password),
            host_port: DEFAULT_HOST_PORT,
            discovery_port: DEFAULT_DISCOVERY_PORT,
            monitor_index: 0,
            allow_input: true,
            allow_multiple_viewers: true,
            auto_start: false,
            minimize_to_tray: true,
            master_password_set: baked_master.is_some(),
            auto_update: false,
            viewer_preset: "balanced".to_string(),
            relay_defaults_applied: !relay_url.is_empty(),
            relay_url,
            relay_secret,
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
        // Remote input is always allowed for the primary viewer; view-only is
        // a viewer-side mode (Ctrl+Alt+V), not a stored host setting.
        self.allow_input = true;
        // Updates are manual only for now, even for configs saved when the
        // automatic-update preference could still be toggled.
        self.auto_update = false;
        self.relay_url = if self.relay_url.trim().is_empty() {
            String::new()
        } else {
            crate::engine::relay::normalize_base(&self.relay_url).unwrap_or_default()
        };
        self.relay_secret = self.relay_secret.trim().to_string();
        Ok(self)
    }
}

/// Offers the relay settings compiled into this build exactly once. A config
/// that already has a relay URL keeps it; a config whose relay was cleared
/// later is not overwritten because `relay_defaults_applied` stays set.
fn seed_baked_relay(config: &mut Config) {
    seed_relay(config, rdesk_core::baked_relay());
}

fn seed_relay(config: &mut Config, baked: Option<(&str, &str)>) {
    if config.relay_defaults_applied {
        return;
    }
    // A relay the user already configured wins and is marked as handled.
    if !config.relay_url.trim().is_empty() {
        config.relay_defaults_applied = true;
        return;
    }
    // Nothing baked in this build: stay unseeded so a baked build can still
    // fill the fields later.
    if let Some((url, secret)) = baked {
        config.relay_url = url.to_string();
        config.relay_secret = secret.to_string();
        config.relay_defaults_applied = true;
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
            let mut config = config;
            seed_baked_relay(&mut config);
            // A baked master password means the user never needs the first-run
            // password prompt; the service applies the password itself.
            if rdesk_core::baked_master_password().is_some() {
                config.master_password_set = true;
            }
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

    fn blank_relay(config: &mut Config) {
        config.relay_url.clear();
        config.relay_secret.clear();
        config.relay_defaults_applied = false;
    }

    #[test]
    fn baked_relay_is_seeded_once() {
        let baked = Some(("wss://relay.example.com", "0123456789abcdef"));

        let mut config = Config::default();
        blank_relay(&mut config);
        seed_relay(&mut config, baked);
        assert_eq!(config.relay_url, "wss://relay.example.com");
        assert_eq!(config.relay_secret, "0123456789abcdef");
        assert!(config.relay_defaults_applied);

        // Clearing the relay afterwards is a deliberate choice and sticks.
        blank_relay(&mut config);
        config.relay_defaults_applied = true;
        seed_relay(&mut config, baked);
        assert!(config.relay_url.is_empty());
    }

    #[test]
    fn existing_relay_is_never_overwritten() {
        let mut config = Config::default();
        config.relay_url = "wss://mine.example.com".to_string();
        config.relay_secret = "my-own-secret-value".to_string();
        config.relay_defaults_applied = false;

        seed_relay(
            &mut config,
            Some(("wss://relay.example.com", "0123456789abcdef")),
        );
        assert_eq!(config.relay_url, "wss://mine.example.com");
        assert_eq!(config.relay_secret, "my-own-secret-value");
        assert!(config.relay_defaults_applied);
    }

    #[test]
    fn default_matches_baked_relay() {
        let config = Config::default();
        match rdesk_core::baked_relay() {
            Some((url, secret)) => {
                assert_eq!(config.relay_url, url);
                assert_eq!(config.relay_secret, secret);
                assert!(config.relay_defaults_applied);
            }
            None => {
                assert!(config.relay_url.is_empty());
                assert!(config.relay_secret.is_empty());
                assert!(!config.relay_defaults_applied);
            }
        }
    }

    #[test]
    fn unbaked_build_leaves_config_seedable() {
        let mut config = Config::default();
        blank_relay(&mut config);

        seed_relay(&mut config, None);
        assert!(!config.relay_defaults_applied);
        assert!(config.relay_url.is_empty());

        // A later baked build still fills the fields.
        seed_relay(
            &mut config,
            Some(("wss://relay.example.com", "0123456789abcdef")),
        );
        assert_eq!(config.relay_url, "wss://relay.example.com");
        assert!(config.relay_defaults_applied);
    }

    #[test]
    fn missing_seed_flag_deserializes_as_unseeded() {
        // Older configs have no flag; they must still receive the baked relay.
        let raw = r#"{"id":"123456789","relayUrl":"","relaySecret":""}"#;
        let config: Config = serde_json::from_str(raw).unwrap();
        assert!(!config.relay_defaults_applied);

        let mut config = config;
        seed_relay(&mut config, Some(("wss://relay.example.com", "0123456789abcdef")));
        assert_eq!(config.relay_url, "wss://relay.example.com");
    }
}
