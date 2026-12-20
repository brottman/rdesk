//! Local configuration and address-book persistence for the egui app.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use rdesk_core::util;

const MAX_ADDRESS_NOTES: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AddressEntry {
    pub id: String,
    pub label: String,
    pub target: String,
    pub host_id: String,
    pub notes: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub last_connected: Option<u64>,
}

impl AddressEntry {
    pub fn new(label: String, target: String, host_id: String, notes: String) -> Self {
        let now = util::now_ms();
        Self {
            id: util::random_hex(8),
            label,
            target,
            host_id,
            notes,
            created_at: now,
            updated_at: now,
            last_connected: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPlace {
    pub path: String,
    pub label: String,
    pub at: u64,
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
    pub relay_url: String,
    pub relay_secret: String,
    pub address_book: Vec<AddressEntry>,
    pub address_book_seeded: bool,
    pub recent: Vec<RecentEntry>,
    /// Remembered Wake-on-LAN MACs keyed by `id:<host id>` or `target:<addr>`.
    pub wol_macs: HashMap<String, String>,
    /// Pinned remote folders per host, used by the file transfer panel.
    pub file_places: HashMap<String, Vec<SavedPlace>>,
    /// Last display index chosen per host, restored on the next session.
    pub display_prefs: HashMap<String, usize>,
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
            relay_url,
            relay_secret,
            address_book: Vec::new(),
            address_book_seeded: false,
            recent: Vec::new(),
            wol_macs: HashMap::new(),
            file_places: HashMap::new(),
            display_prefs: HashMap::new(),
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
        if self.relay_url.trim().is_empty() {
            self.relay_url.clear();
            self.relay_secret.clear();
        }
        for entry in &mut self.address_book {
            if entry.id.trim().is_empty() {
                entry.id = util::random_hex(8);
            }
            if entry.host_id.is_empty() {
                entry.host_id = host_id_from_target(&entry.target).unwrap_or_default();
            }
        }
        dedupe_address_book(&mut self.address_book);
        self.wol_macs
            .retain(|_, value| match rdesk_core::wol::parse_mac(value) {
                Ok(mac) => {
                    *value = rdesk_core::wol::format_mac(mac);
                    true
                }
                Err(_) => false,
            });
        for places in self.file_places.values_mut() {
            places.retain(|place| !place.path.trim().is_empty());
            places.truncate(12);
        }
        self
    }

    pub fn remembered_mac(&self, host_id: &str, target: &str) -> String {
        self.wol_macs
            .get(&wol_key(host_id, target))
            .cloned()
            .unwrap_or_default()
    }

    pub fn remember_mac(&mut self, host_id: &str, target: &str, mac: &str) -> bool {
        let Ok(parsed) = rdesk_core::wol::parse_mac(mac) else {
            return false;
        };
        self.wol_macs.insert(
            wol_key(host_id, target),
            rdesk_core::wol::format_mac(parsed),
        );
        true
    }

    pub fn places_for_host(&self, host_id: &str) -> Vec<SavedPlace> {
        let key = place_key(host_id);
        self.file_places.get(&key).cloned().unwrap_or_default()
    }

    pub fn set_places_for_host(&mut self, host_id: &str, mut places: Vec<SavedPlace>) {
        places.truncate(12);
        let key = place_key(host_id);
        if places.is_empty() {
            self.file_places.remove(&key);
        } else {
            self.file_places.insert(key, places);
        }
    }

    pub fn remembered_display(&self, host_id: &str) -> Option<usize> {
        if host_id.trim().is_empty() {
            return None;
        }
        self.display_prefs.get(host_id.trim()).copied()
    }

    pub fn remember_display(&mut self, host_id: &str, index: usize) {
        if !host_id.trim().is_empty() {
            self.display_prefs.insert(host_id.trim().to_string(), index);
        }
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

pub fn wol_key(host_id: &str, target: &str) -> String {
    let id = host_id.trim();
    if !id.is_empty() {
        return format!("id:{id}");
    }
    let clean = target.trim();
    let clean = clean
        .strip_prefix("relay:")
        .or_else(|| clean.strip_prefix("RELAY:"))
        .unwrap_or(clean)
        .trim();
    if util::normalize_id(clean).is_some() {
        format!("id:{clean}")
    } else {
        format!("target:{}", target.trim().to_lowercase())
    }
}

pub fn place_key(host_id: &str) -> String {
    let id = host_id.trim();
    if id.is_empty() {
        "unknown".to_string()
    } else {
        id.to_string()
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

fn host_id_from_target(target: &str) -> Option<String> {
    let trimmed = target.trim();
    let candidate = trimmed
        .strip_prefix("relay:")
        .or_else(|| trimmed.strip_prefix("RELAY:"))
        .unwrap_or(trimmed);
    util::normalize_id(candidate)
}

fn sanitize_address_notes(raw: &str) -> String {
    raw.chars()
        .filter(|character| !character.is_control() || *character == '\n')
        .take(MAX_ADDRESS_NOTES)
        .collect::<String>()
        .trim()
        .to_string()
}

fn sort_address_book(entries: &mut [AddressEntry]) {
    entries.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Collapse entries that refer to the same device, keeping the most recently
/// updated one. A host ID is authoritative; without one the address is used.
fn dedupe_address_book(entries: &mut Vec<AddressEntry>) {
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_at));
    let mut seen = HashSet::new();
    entries.retain(|entry| {
        let key = if entry.host_id.is_empty() {
            format!("target:{}", entry.target.to_lowercase())
        } else {
            format!("host:{}", entry.host_id)
        };
        seen.insert(key)
    });
    sort_address_book(entries);
}

/// Add or update an address book contact. Existing contacts for the same host
/// ID or dialed address are updated instead of duplicated.
pub fn save_address_entry(
    config: &mut EguiConfig,
    id: &str,
    label: &str,
    target: &str,
    host_id: &str,
    notes: &str,
) -> Result<(), String> {
    let target = util::sanitize_target(target)
        .ok_or_else(|| "Enter a 9-digit ID or an IP:port address.".to_string())?;
    let host_id = util::normalize_id(host_id)
        .or_else(|| host_id_from_target(&target))
        .unwrap_or_default();
    let label = if label.trim().is_empty() {
        if host_id.is_empty() {
            target.clone()
        } else {
            host_id.clone()
        }
    } else {
        util::sanitize_label(label, 64)
    };
    let notes = sanitize_address_notes(notes);
    let now = util::now_ms();

    let index = if id.is_empty() {
        None
    } else {
        config.address_book.iter().position(|entry| entry.id == id)
    }
    .or_else(|| {
        config.address_book.iter().position(|entry| {
            (!host_id.is_empty() && entry.host_id == host_id)
                || entry.target.eq_ignore_ascii_case(&target)
        })
    });

    match index {
        Some(index) => {
            let entry = &mut config.address_book[index];
            entry.label = label;
            entry.target = target;
            if !host_id.is_empty() {
                entry.host_id = host_id;
            }
            entry.notes = notes;
            entry.updated_at = now;
        }
        None => config.address_book.push(AddressEntry {
            id: util::random_hex(8),
            label,
            target,
            host_id,
            notes,
            created_at: now,
            updated_at: now,
            last_connected: None,
        }),
    }

    dedupe_address_book(&mut config.address_book);
    save(config)
}

/// Record a successful connection. Existing entries keep the label and notes
/// the user chose; only the connection time (and a missing ID) is updated.
pub fn touch_address_entry(config: &mut EguiConfig, target: &str, label: &str, host_id: &str) {
    let Some(target) = util::sanitize_target(target) else {
        return;
    };
    let host_id = util::normalize_id(host_id)
        .or_else(|| host_id_from_target(&target))
        .unwrap_or_default();
    let label = util::sanitize_label(label, 64);
    let now = util::now_ms();

    let existing = config.address_book.iter_mut().find(|entry| {
        (!host_id.is_empty() && entry.host_id == host_id)
            || entry.target.eq_ignore_ascii_case(&target)
    });
    match existing {
        Some(entry) => {
            entry.last_connected = Some(now);
            entry.updated_at = now;
            if entry.label.trim().is_empty() || entry.label == "Unknown" {
                entry.label = label;
            }
            if entry.host_id.is_empty() && !host_id.is_empty() {
                entry.host_id = host_id;
            }
        }
        None => config.address_book.push(AddressEntry {
            id: util::random_hex(8),
            label,
            target,
            host_id,
            notes: String::new(),
            created_at: now,
            updated_at: now,
            last_connected: Some(now),
        }),
    }

    dedupe_address_book(&mut config.address_book);
    let _ = save(config);
}

/// Remove an address book contact permanently.
pub fn remove_address_entry(config: &mut EguiConfig, id: &str) -> Result<(), String> {
    config.address_book.retain(|entry| entry.id != id);
    save(config)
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
#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rdesk-egui-config-{tag}-{}", util::random_hex(6)));
        let _ = fs::create_dir_all(&dir);
        dir.join("config.json")
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_config_path<T>(path: &PathBuf, run: impl FnOnce() -> T) -> T {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let previous = std::env::var("RDESK_EGUI_CONFIG").ok();
        std::env::set_var("RDESK_EGUI_CONFIG", path);
        let result = run();
        match previous {
            Some(value) => std::env::set_var("RDESK_EGUI_CONFIG", value),
            None => std::env::remove_var("RDESK_EGUI_CONFIG"),
        }
        result
    }

    #[test]
    fn address_entries_are_saved_deduped_and_removed() {
        let path = temp_path("address-save");
        let mut config = EguiConfig::default();
        with_config_path(&path, || {
            save_address_entry(&mut config, "", " Lab PC ", "192.168.1.20:47100", "", "")
                .expect("save");
            assert_eq!(config.address_book.len(), 1);
            assert_eq!(config.address_book[0].label, "Lab PC");
            assert!(config.address_book[0].host_id.is_empty());
            assert!(config.address_book[0].updated_at > 0);

            // Same address updates instead of duplicating.
            save_address_entry(&mut config, "", "Lab machine", "192.168.1.20:47100", "", "")
                .expect("save");
            assert_eq!(config.address_book.len(), 1);
            assert_eq!(config.address_book[0].label, "Lab machine");

            // Relay IDs dedupe by normalized host ID.
            save_address_entry(&mut config, "", "Office", "relay:123456789", "", "").expect("save");
            assert_eq!(config.address_book.len(), 2);
            save_address_entry(&mut config, "", "Office PC", "123456789", "", "").expect("save");
            assert_eq!(config.address_book.len(), 2);
            let office = config
                .address_book
                .iter()
                .find(|entry| entry.host_id == "123456789")
                .expect("office");
            assert_eq!(office.label, "Office PC");

            assert!(save_address_entry(&mut config, "", "Bad", "", "", "").is_err());

            let lab = config
                .address_book
                .iter()
                .find(|entry| entry.label == "Lab machine")
                .expect("lab")
                .id
                .clone();
            remove_address_entry(&mut config, &lab).expect("remove");
            assert_eq!(config.address_book.len(), 1);
        });
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn connecting_touches_entries_without_overwriting_labels() {
        let path = temp_path("address-touch");
        let mut config = EguiConfig::default();
        with_config_path(&path, || {
            save_address_entry(&mut config, "", "Studio", "relay:123456789", "", "").expect("save");
            assert_eq!(config.address_book[0].last_connected, None);

            sleep_ms(2);
            touch_address_entry(&mut config, "relay:123456789", "DESKTOP-ABC", "123456789");
            assert_eq!(config.address_book.len(), 1);
            assert_eq!(config.address_book[0].label, "Studio");
            let touched = config.address_book[0].last_connected.expect("timestamp");
            assert!(touched > 0);

            // A new successful connection is added automatically.
            touch_address_entry(&mut config, "192.168.1.50:47100", "Laptop", "");
            assert_eq!(config.address_book.len(), 2);
            assert!(config
                .address_book
                .iter()
                .any(|entry| entry.label == "Laptop"));
        });
        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn legacy_address_entries_load_and_validate() {
        let raw = r#"{
            "id": "123456789",
            "password": "secret123",
            "addressBook": [
                {"id": "", "label": "Legacy", "target": "relay:555666777", "hostId": "", "notes": "old"}
            ]
        }"#;
        let config: EguiConfig = serde_json::from_str(raw).expect("parse");
        let config = config.validate();
        assert_eq!(config.address_book.len(), 1);
        assert!(!config.address_book[0].id.is_empty());
        assert_eq!(config.address_book[0].host_id, "555666777");
        assert_eq!(config.address_book[0].last_connected, None);
    }

    fn sleep_ms(ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}
