//! Address book: durable contacts for remote devices.
//!
//! This store is deliberately separate from the password vault
//! (`saved_devices.json`). The vault is keyed by host ID and holds only DPAPI
//! ciphertext; the address book holds labels, addresses, and notes, and may
//! contain devices that never had a password saved. On first use the existing
//! saved devices are imported so an upgrade keeps the user's list.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::secrets::SavedDevice;
use crate::util;

const STORE_FILE: &str = "address_book.json";
const MAX_NOTES: usize = 500;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AddressBookEntry {
    pub id: String,
    pub label: String,
    pub target: String,
    pub host_id: String,
    pub notes: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub last_connected: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    entries: Vec<AddressBookEntry>,
    /// Whether the password vault has already been imported. Deleting every
    /// entry must not resurrect old saved devices.
    seeded: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressEntryDraft {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub target: String,
    #[serde(default)]
    pub host_id: String,
    #[serde(default)]
    pub notes: String,
}

fn store_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|err| format!("Could not resolve the app config directory: {err}"))?;
    Ok(dir.join(STORE_FILE))
}

pub fn list_or_seed(
    app: &AppHandle,
    saved: &[SavedDevice],
) -> Result<Vec<AddressBookEntry>, String> {
    list_or_seed_at(&store_path(app)?, saved)
}

pub fn save(app: &AppHandle, draft: AddressEntryDraft) -> Result<Vec<AddressBookEntry>, String> {
    save_at(&store_path(app)?, draft)
}

pub fn remove(app: &AppHandle, id: &str) -> Result<Vec<AddressBookEntry>, String> {
    remove_at(&store_path(app)?, id)
}

pub fn touch(
    app: &AppHandle,
    target: &str,
    label: &str,
    host_id: &str,
) -> Result<Vec<AddressBookEntry>, String> {
    touch_at(&store_path(app)?, target, label, host_id)
}

fn list_or_seed_at(path: &Path, saved: &[SavedDevice]) -> Result<Vec<AddressBookEntry>, String> {
    let mut store = load_store(path);
    if !store.seeded {
        for device in saved {
            store.entries.push(AddressBookEntry {
                id: util::random_hex(8),
                label: if device.label.trim().is_empty() {
                    util::sanitize_label(&device.target, 64)
                } else {
                    device.label.clone()
                },
                target: device.target.clone(),
                host_id: device.host_id.clone(),
                notes: String::new(),
                created_at: device.updated_at,
                updated_at: device.updated_at,
                last_connected: Some(device.updated_at),
            });
        }
        dedupe(&mut store.entries);
        store.seeded = true;
        write_store(path, &store)?;
    }
    Ok(sorted(store.entries))
}

fn save_at(path: &Path, draft: AddressEntryDraft) -> Result<Vec<AddressBookEntry>, String> {
    let target = util::sanitize_target(&draft.target)
        .ok_or_else(|| "Enter a remote ID or an IP:port address.".to_string())?;
    let host_id = util::normalize_id(&draft.host_id)
        .or_else(|| host_id_from_target(&target))
        .unwrap_or_default();
    let label = if draft.label.trim().is_empty() {
        util::sanitize_label(if host_id.is_empty() { &target } else { &host_id }, 64)
    } else {
        util::sanitize_label(&draft.label, 64)
    };
    let notes = sanitize_notes(&draft.notes);
    let now = util::now_ms();

    let mut store = load_store(path);
    let index = if draft.id.is_empty() {
        None
    } else {
        store.entries.iter().position(|entry| entry.id == draft.id)
    }
    .or_else(|| {
        store.entries.iter().position(|entry| {
            (!host_id.is_empty() && entry.host_id == host_id)
                || entry.target.eq_ignore_ascii_case(&target)
        })
    });

    match index {
        Some(index) => {
            let entry = &mut store.entries[index];
            entry.label = label;
            entry.target = target;
            if !host_id.is_empty() {
                entry.host_id = host_id;
            }
            entry.notes = notes;
            entry.updated_at = now;
        }
        None => store.entries.push(AddressBookEntry {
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

    dedupe(&mut store.entries);
    write_store(path, &store)?;
    Ok(sorted(store.entries))
}

fn remove_at(path: &Path, id: &str) -> Result<Vec<AddressBookEntry>, String> {
    let mut store = load_store(path);
    store.entries.retain(|entry| entry.id != id);
    write_store(path, &store)?;
    Ok(sorted(store.entries))
}

/// Records a successful connection. Existing entries keep the label and notes
/// the user chose; only the connection time (and a missing ID) is updated.
fn touch_at(
    path: &Path,
    target: &str,
    label: &str,
    host_id: &str,
) -> Result<Vec<AddressBookEntry>, String> {
    let target = util::sanitize_target(target)
        .ok_or_else(|| "The connected address is not valid.".to_string())?;
    let host_id = util::normalize_id(host_id)
        .or_else(|| host_id_from_target(&target))
        .unwrap_or_default();
    let label = util::sanitize_label(label, 64);
    let now = util::now_ms();

    let mut store = load_store(path);
    let existing = store.entries.iter_mut().find(|entry| {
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
        None => store.entries.push(AddressBookEntry {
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

    write_store(path, &store)?;
    Ok(sorted(store.entries))
}

fn host_id_from_target(target: &str) -> Option<String> {
    let trimmed = target.trim();
    let candidate = trimmed.strip_prefix("relay:").unwrap_or(trimmed);
    util::normalize_id(candidate)
}

fn sanitize_notes(raw: &str) -> String {
    raw.chars()
        .filter(|character| !character.is_control() || *character == '\n')
        .take(MAX_NOTES)
        .collect::<String>()
        .trim()
        .to_string()
}

fn sorted(mut entries: Vec<AddressBookEntry>) -> Vec<AddressBookEntry> {
    entries.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    entries
}

/// Collapse entries that refer to the same device, keeping the most recently
/// updated one. A host ID is authoritative; without one the address is used.
fn dedupe(entries: &mut Vec<AddressBookEntry>) {
    entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let mut seen = HashSet::new();
    entries.retain(|entry| {
        let key = if entry.host_id.is_empty() {
            format!("target:{}", entry.target.to_lowercase())
        } else {
            format!("host:{}", entry.host_id)
        };
        seen.insert(key)
    });
}

fn load_store(path: &Path) -> Store {
    let Ok(raw) = fs::read_to_string(path) else {
        return Store::default();
    };
    match serde_json::from_str::<Store>(&raw) {
        Ok(store) => store,
        Err(_) => {
            let backup = path.with_file_name(format!(
                "address_book.corrupt.{}.json",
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
            .map_err(|err| format!("Could not create {}: {err}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(store)
        .map_err(|err| format!("Could not serialize the address book: {err}"))?;
    fs::write(path, json).map_err(|err| format!("Could not write {}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rdesk-address-{tag}-{}", util::random_hex(6)));
        fs::create_dir_all(&dir).expect("temp dir");
        dir.join(STORE_FILE)
    }

    fn draft(id: &str, label: &str, target: &str) -> AddressEntryDraft {
        AddressEntryDraft {
            id: id.to_string(),
            label: label.to_string(),
            target: target.to_string(),
            host_id: String::new(),
            notes: String::new(),
        }
    }

    #[test]
    fn entries_are_saved_deduped_and_removed() {
        let path = temp_path("save");

        let entries = save_at(&path, draft("", " Lab PC ", "192.168.1.20:47100")).expect("save");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label, "Lab PC");
        assert!(entries[0].host_id.is_empty());

        // A second entry for the same address updates it instead of duplicating.
        let entries = save_at(&path, draft("", "Lab machine", "192.168.1.20:47100")).expect("save");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label, "Lab machine");

        // Relay IDs are recognized and deduped by host ID.
        let entries = save_at(&path, draft("", "Office", "relay:123456789")).expect("save");
        assert_eq!(entries.len(), 2);
        let office = entries
            .iter()
            .find(|entry| entry.label == "Office")
            .expect("office entry");
        assert_eq!(office.host_id, "123456789");
        let entries = save_at(&path, draft("", "Office PC", "123456789")).expect("save");
        assert_eq!(entries.len(), 2);
        let office = entries
            .iter()
            .find(|entry| entry.label == "Office PC")
            .expect("renamed office entry");
        assert_eq!(office.host_id, "123456789");

        let lab = entries
            .iter()
            .find(|entry| entry.label == "Lab machine")
            .expect("lab entry");
        assert!(remove_at(&path, &lab.id).expect("remove").len() == 1);

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn connecting_records_time_without_overwriting_the_label() {
        let path = temp_path("touch");

        let entries = save_at(&path, draft("", "Studio", "relay:123456789")).expect("save");
        let first_seen = entries[0].last_connected;
        assert_eq!(first_seen, None);

        let entries = touch_at(&path, "relay:123456789", "DESKTOP-ABC", "123456789")
            .expect("touch");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label, "Studio");
        assert!(entries[0].last_connected.is_some());

        // A new successful connection is added automatically.
        let entries =
            touch_at(&path, "192.168.1.50:47100", "Laptop", "").expect("touch");
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|entry| entry.label == "Laptop"));

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn saved_devices_are_imported_once() {
        let path = temp_path("seed");
        let saved = vec![SavedDevice {
            host_id: "123456789".to_string(),
            label: "Lab".to_string(),
            target: "relay:123456789".to_string(),
            updated_at: 42,
        }];

        let entries = list_or_seed_at(&path, &saved).expect("seed");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].label, "Lab");
        assert_eq!(entries[0].host_id, "123456789");

        // Deleting the entry must not re-import it later.
        let entries = remove_at(&path, &entries[0].id).expect("remove");
        assert!(entries.is_empty());
        assert!(list_or_seed_at(&path, &saved).expect("list").is_empty());

        let _ = fs::remove_dir_all(path.parent().expect("parent"));
    }
}
