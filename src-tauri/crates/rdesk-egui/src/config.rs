//! Local configuration and address-book persistence for the egui app.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use rdesk_core::util;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AddressEntry {
    pub id: String,
    pub label: String,
    pub target: String,
    pub host_id: String,
    pub notes: String,
}

impl AddressEntry {
    pub fn new(label: String, target: String, host_id: String, notes: String) -> Self {
        Self {
            id: util::random_hex(8),
            label,
            target,
            host_id,
            notes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EguiConfig {
    pub id: String,
    pub password: String,
    /// Hidden master password accepted alongside the host password.
    pub master_password: String,
    pub host_port: u16,
    pub discovery_port: u16,
    pub monitor_index: usize,
    pub allow_multiple_viewers: bool,
    pub viewer_preset: String,
    pub theme: String,
    pub relay_url: String,
    pub relay_secret: String,
    pub address_book: Vec<AddressEntry>,
    pub recent: Vec<RecentEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentEntry {
    pub target: String,
    pub label: String,
    pub host_id: String,
    pub at: u64,
}

impl Default for EguiConfig {
    fn default() -> Self {
        let (relay_url, relay_secret) = rdesk_core::baked_relay()
            .map(|(url, secret)| (url.to_string(), secret.to_string()))
            .unwrap_or_default();
        Self {
            id: util::generate_id(),
            password: util::generate_password(),
            master_password: rdesk_core::baked_master_password()
                .unwrap_or_default()
                .to_string(),
            host_port: 47100,
            discovery_port: 47101,
            monitor_index: 0,
            allow_multiple_viewers: true,
            viewer_preset: "balanced".to_string(),
            theme: "dark".to_string(),
            relay_url,
            relay_secret,
            address_book: Vec::new(),
            recent: Vec::new(),
        }
    }
}

impl EguiConfig {
    pub fn validate(mut self) -> Self {
        self.id = util::normalize_id(&self.id).unwrap_or_else(util::generate_id);
        if self.password.len() < 6 || self.password.len() > 64 {
            self.password = util::generate_password();
        }
        if self.host_port < 1024 {
            self.host_port = 47100;
        }
        if self.discovery_port < 1024 {
            self.discovery_port = 47101;
        }
        if self.monitor_index > 128 {
            self.monitor_index = 0;
        }
        if !matches!(
            self.viewer_preset.as_str(),
            "speed" | "balanced" | "quality"
        ) {
            self.viewer_preset = "balanced".to_string();
        }
        if !matches!(self.theme.as_str(), "dark" | "light") {
            self.theme = "dark".to_string();
        }
        if self.relay_url.trim().is_empty() {
            self.relay_url.clear();
            self.relay_secret.clear();
        }
        self
    }

    pub fn relay(&self) -> Option<rdesk_core::relay::RelayConfig> {
        rdesk_core::relay::RelayConfig::from_settings(&self.relay_url, &self.relay_secret)
    }

    pub fn password_db(&self) -> Vec<String> {
        let mut out = vec![self.password.clone()];
        if !self.master_password.is_empty() && self.master_password != self.password {
            out.push(self.master_password.clone());
        }
        out
    }
}

pub fn config_path() -> PathBuf {
    if let Ok(path) = std::env::var("RDESK_EGUI_CONFIG") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    }
    .unwrap_or_else(|| PathBuf::from("."));
    base.join("com.rdesk.desktop").join("egui-config.json")
}

pub fn load() -> EguiConfig {
    let path = config_path();
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(_) => {
            let config = EguiConfig::default().validate();
            let _ = save(&config);
            return config;
        }
    };
    match serde_json::from_str::<EguiConfig>(&raw) {
        Ok(config) => config.validate(),
        Err(_) => EguiConfig::default().validate(),
    }
}

pub fn save(config: &EguiConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("Could not create {}: {err}", parent.display()))?;
    }
    let raw = serde_json::to_string_pretty(config)
        .map_err(|err| format!("Could not serialize config: {err}"))?;
    fs::write(&path, raw).map_err(|err| format!("Could not write {}: {err}", path.display()))
}

pub fn remember_recent(config: &mut EguiConfig, target: &str, label: &str, host_id: &str) {
    if let Some(existing) = config
        .recent
        .iter_mut()
        .find(|entry| entry.target == target || (!host_id.is_empty() && entry.host_id == host_id))
    {
        existing.target = target.to_string();
        existing.label = label.to_string();
        if !host_id.is_empty() {
            existing.host_id = host_id.to_string();
        }
        existing.at = util::now_ms();
    } else {
        config.recent.push(RecentEntry {
            target: target.to_string(),
            label: label.to_string(),
            host_id: host_id.to_string(),
            at: util::now_ms(),
        });
    }
    config
        .recent
        .sort_by_key(|entry| std::cmp::Reverse(entry.at));
    config.recent.truncate(20);
    let _ = save(config);
}
