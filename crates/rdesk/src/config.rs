//! Local configuration and address-book persistence for rDesk.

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
pub struct Config {
    pub id: String,
    pub password: String,
    /// Hidden master password accepted alongside the host password.
    pub master_password: String,
    pub host_port: u16,
    pub discovery_port: u16,
    pub monitor_index: usize,
    pub allow_multiple_viewers: bool,
    /// Start the in-process host automatically when the GUI opens.
    pub auto_start: bool,
    /// Desktop only: closing the window hides it to the tray instead of quitting.
    pub minimize_to_tray: bool,
    /// Whether the user explicitly opted into hiding on close. Older configs
    /// defaulted `minimize_to_tray` to true before this switch existed; they
    /// are migrated back to closing the window until the user turns it on.
    #[serde(default)]
    pub minimize_to_tray_explicit: bool,
    /// Whether the first-run master-password prompt has been answered.
    pub master_password_set: bool,
    /// SHA-256 hex of the baked master password that was last applied.
    pub master_password_seed: String,
    /// Latest GitHub-published release version, remembered as an offline
    /// fallback for remote-update comparisons.
    #[serde(default)]
    pub latest_published_version: String,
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

impl Default for Config {
    fn default() -> Self {
        let (relay_url, relay_secret) = rdesk_core::baked_relay()
            .map(|(url, secret)| (url.to_string(), secret.to_string()))
            .unwrap_or_default();
        let baked_master = rdesk_core::baked_master_password();
        Self {
            id: util::generate_id(),
            password: util::generate_password(),
            master_password: baked_master.unwrap_or_default().to_string(),
            host_port: 47100,
            discovery_port: 47101,
            monitor_index: 0,
            allow_multiple_viewers: true,
            auto_start: false,
            minimize_to_tray: false,
            minimize_to_tray_explicit: false,
            master_password_set: baked_master.is_some(),
            master_password_seed: baked_master.map(sha256_hex).unwrap_or_default(),
            latest_published_version: String::new(),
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

impl Config {
    pub fn validate(mut self) -> Self {
        self.id = util::normalize_id(&self.id).unwrap_or_else(util::generate_id);
        if self.password.len() < 6 || self.password.len() > 64 {
            self.password = util::generate_password();
        }
        if !self.master_password.is_empty()
            && (self.master_password.len() < 12 || self.master_password.len() > 64)
        {
            self.master_password.clear();
        }
        if !self.master_password.is_empty() {
            self.master_password_set = true;
        }
        if !self.minimize_to_tray_explicit {
            self.minimize_to_tray = false;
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
        self.latest_published_version = self
            .latest_published_version
            .trim()
            .trim_start_matches(['v', 'V'])
            .chars()
            .take(32)
            .collect();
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

    /// Applies the hidden system master password compiled into this build, if
    /// any. An older build that stored the baked master as the host password is
    /// migrated by moving it to the master slot and generating a user password.
    pub fn apply_baked_master(&mut self) {
        seed_master_password(self, rdesk_core::baked_master_password());
    }

    pub fn password_db(&self) -> Vec<String> {
        let mut out = vec![self.password.clone()];
        if !self.master_password.is_empty() && self.master_password != self.password {
            out.push(self.master_password.clone());
        }
        out
    }
}

/// SHA-256 hex of a string, used to track which baked master password seed a
/// config already applied without storing the seed itself.
pub fn sha256_hex(value: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn seed_master_password(config: &mut Config, baked: Option<&str>) {
    let Some(baked) = baked else {
        return;
    };
    let seed = sha256_hex(baked);
    if config.master_password_seed == seed {
        return;
    }
    if config.master_password.trim().is_empty() && config.password == baked {
        config.password = util::generate_password();
    }
    config.master_password = baked.to_string();
    config.master_password_seed = seed;
    config.master_password_set = true;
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
    if let Ok(path) = std::env::var("RDESK_CONFIG") {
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
    base.join("com.rdesk.desktop").join("config.json")
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyAddressBook {
    entries: Vec<AddressEntry>,
    seeded: bool,
}

/// Import the bookmarks kept in the legacy sidecar file on first launch.
/// New configs store the book inline; older configs only need this once.
fn import_legacy_address_book(path: &std::path::Path, config: &mut Config) {
    if let Ok(book_raw) = fs::read_to_string(path.with_file_name("address_book.json")) {
        if let Ok(book) = serde_json::from_str::<LegacyAddressBook>(&book_raw) {
            config.address_book = book.entries;
            config.address_book_seeded = book.seeded || !config.address_book.is_empty();
        }
    }
}

pub fn load() -> Config {
    let path = config_path();

    // Migrate the pre-unification egui config file once, then remove it.
    let legacy_path = path.with_file_name("egui-config.json");
    if let Ok(raw) = fs::read_to_string(&legacy_path) {
        if let Ok(mut config) = serde_json::from_str::<Config>(&raw) {
            config.minimize_to_tray_explicit = false;
            config.apply_baked_master();
            let config = config.validate();
            if save(&config).is_ok() {
                let _ = fs::remove_file(&legacy_path);
            }
            return config;
        }
    }

    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(_) => {
            let mut config = Config::default();
            config.apply_baked_master();
            let config = config.validate();
            let _ = save(&config);
            return config;
        }
    };
    match serde_json::from_str::<Config>(&raw) {
        Ok(mut config) => {
            if !config.address_book_seeded {
                import_legacy_address_book(&path, &mut config);
            }
            config.minimize_to_tray_explicit = false;
            config.apply_baked_master();
            let config = config.validate();
            let _ = save(&config);
            config
        }
        Err(_) => Config::default().validate(),
    }
}

pub fn save(config: &Config) -> Result<(), String> {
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
    config: &mut Config,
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
pub fn touch_address_entry(config: &mut Config, target: &str, label: &str, host_id: &str) {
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
pub fn remove_address_entry(config: &mut Config, id: &str) -> Result<(), String> {
    config.address_book.retain(|entry| entry.id != id);
    save(config)
}

pub fn remember_recent(config: &mut Config, target: &str, label: &str, host_id: &str) {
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
            std::env::temp_dir().join(format!("rdesk-config-{tag}-{}", util::random_hex(6)));
        let _ = fs::create_dir_all(&dir);
        dir.join("config.json")
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_config_path<T>(path: &PathBuf, run: impl FnOnce() -> T) -> T {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let previous = std::env::var("RDESK_CONFIG").ok();
        std::env::set_var("RDESK_CONFIG", path);
        let result = run();
        match previous {
            Some(value) => std::env::set_var("RDESK_CONFIG", value),
            None => std::env::remove_var("RDESK_CONFIG"),
        }
        result
    }

    #[test]
    fn address_entries_are_saved_deduped_and_removed() {
        let path = temp_path("address-save");
        let mut config = Config::default();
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
        let mut config = Config::default();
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
        let config: Config = serde_json::from_str(raw).expect("parse");
        let config = config.validate();
        assert_eq!(config.address_book.len(), 1);
        assert!(!config.address_book[0].id.is_empty());
        assert_eq!(config.address_book[0].host_id, "555666777");
        assert_eq!(config.address_book[0].last_connected, None);
    }

    fn sleep_ms(ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }

    #[test]
    fn baked_master_seeding_updates_once_and_preserves_user_password() {
        let mut config = Config {
            password: "my-user-password".to_string(),
            master_password: String::new(),
            master_password_seed: String::new(),
            master_password_set: false,
            ..Default::default()
        };
        seed_master_password(&mut config, Some("old-master-password"));
        assert_eq!(config.master_password, "old-master-password");
        assert_eq!(config.password, "my-user-password");
        assert!(config.master_password_set);
        let seed = config.master_password_seed.clone();
        seed_master_password(&mut config, Some("old-master-password"));
        assert_eq!(config.master_password_seed, seed);

        config.master_password = "custom-master-password".to_string();
        seed_master_password(&mut config, Some("new-master-password"));
        assert_eq!(config.master_password, "new-master-password");
        assert_ne!(config.master_password_seed, seed);

        let mut legacy = Config {
            password: "legacy-baked-master".to_string(),
            master_password: String::new(),
            master_password_set: false,
            ..Default::default()
        };
        seed_master_password(&mut legacy, Some("legacy-baked-master"));
        assert_eq!(legacy.master_password, "legacy-baked-master");
        assert_ne!(legacy.password, "legacy-baked-master");
    }

    #[test]
    fn first_run_and_tray_defaults_are_stable() {
        let config = Config::default();
        assert!(!config.minimize_to_tray);
        assert!(!config.minimize_to_tray_explicit);
        assert!(!config.auto_start);
        assert_eq!(
            config.master_password_set,
            rdesk_core::baked_master_password().is_some()
        );
    }

    #[test]
    fn legacy_config_and_address_book_are_imported_once() {
        let dir = std::env::temp_dir().join(format!(
            "rdesk-import-{}",
            util::random_hex(6)
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let config_path = dir.join("config.json");
        fs::write(
            &config_path,
            r#"{
                "id":"123456789",
                "password":"old-pass",
                "masterPassword":"old-master-pass",
                "hostPort":48000,
                "discoveryPort":48001,
                "monitorIndex":1,
                "allowMultipleViewers":false,
                "autoStart":true,
                "minimizeToTray":true,
                "masterPasswordSet":true,
                "viewerPreset":"quality",
                "relayUrl":"wss://relay.example",
                "relaySecret":"0123456789abcdef0123456789abcdef"
            }"#,
        )
        .expect("old config");
        fs::write(
            dir.join("address_book.json"),
            r#"{
                "entries":[{
                    "id":"abcd1234",
                    "label":"Old target",
                    "target":"127.0.0.1:47177",
                    "hostId":"123456789",
                    "notes":"keep",
                    "createdAt":1,
                    "updatedAt":2,
                    "lastConnected":3
                }],
                "seeded":true
            }"#,
        )
        .expect("old address book");
        let imported = with_config_path(&config_path, load);
        assert_eq!(imported.id, "123456789");
        assert_eq!(imported.password, "old-pass");
        assert_eq!(imported.host_port, 48000);
        assert_eq!(imported.viewer_preset, "quality");
        assert!(imported.auto_start);
        assert!(!imported.minimize_to_tray);
        assert_eq!(imported.address_book.len(), 1);
        assert_eq!(imported.address_book[0].label, "Old target");
        assert_eq!(imported.address_book[0].notes, "keep");
        assert!(imported.address_book_seeded);
        assert!(config_path.exists());

        // Once migrated, later edits to the old files do not overwrite it.
        fs::write(&config_path, r#"{"id":"987654321"}"#).expect("changed config");
        let loaded = with_config_path(&config_path, load);
        assert_eq!(loaded.id, "987654321");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pre_unification_config_is_migrated_and_removed() {
        let dir = std::env::temp_dir().join(format!(
            "rdesk-legacy-config-{}",
            util::random_hex(6)
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let config_path = dir.join("config.json");
        fs::write(dir.join("egui-config.json"), r#"{"id":"555666777","password":"legacy-pass"}"#)
            .expect("legacy config");
        let loaded = with_config_path(&config_path, load);
        assert_eq!(loaded.id, "555666777");
        assert_eq!(loaded.password, "legacy-pass");
        assert!(config_path.exists());
        assert!(!dir.join("egui-config.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_minimize_to_tray_requires_explicit_opt_in() {
        let mut legacy = Config {
            minimize_to_tray: true,
            minimize_to_tray_explicit: false,
            ..Default::default()
        };
        legacy = legacy.validate();
        assert!(!legacy.minimize_to_tray);

        let mut opted_in = Config {
            minimize_to_tray: true,
            minimize_to_tray_explicit: true,
            ..Default::default()
        };
        opted_in = opted_in.validate();
        assert!(opted_in.minimize_to_tray);
    }
}
