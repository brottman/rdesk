//! Startup update check.
//!
//! Every desktop app reads one shared manifest (`index.json`) from the update
//! folder on superheavy, published read-only over HTTP by nginx. The folder
//! only holds installers - the manifest is what tells an app that a newer
//! build exists, so filenames never have to be parsed.
//!
//! Publish a build with `dotfiles/scripts/publish-update.py`, which copies the
//! installer into the folder and rewrites `index.json` (version, url, sha256).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tauri::Manager;

/// Where the update folder is served from. Tried in order; the first that
/// answers with a manifest wins, so a hostname that only resolves on some
/// networks still works (LAN name, LAN address, tailnet address).
const UPDATE_BASE_URLS: [&str; 3] = [
    "http://superheavy:8099",
    "http://192.168.4.20:8099",
    "http://100.96.135.26:8099",
];

/// This app's key inside `index.json`.
const APP_KEY: &str = "rdesk";

const INDEX_TIMEOUT: Duration = Duration::from_secs(6);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Deserialize)]
struct UpdateIndex {
    #[serde(default)]
    apps: HashMap<String, IndexEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct IndexEntry {
    version: String,
    file: String,
    /// Path of the per-app manifest inside the folder, e.g. `rtext/update.json`.
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

/// The installer sits next to the per-app manifest named by `path`; the
/// catalog's own folder is the fallback when no `path` is published.
fn entry_folder(entry: &IndexEntry) -> String {
    entry
        .path
        .as_deref()
        .and_then(|path| path.rsplit_once(['/', '\\']))
        .map(|(folder, _)| folder.trim_matches('/').to_string())
        .filter(|folder| !folder.is_empty())
        .unwrap_or_default()
}

fn entry_url(base: &str, entry: &IndexEntry) -> String {
    let file = entry.file.trim_start_matches('/');
    let folder = entry_folder(entry);
    if folder.is_empty() {
        format!("{base}/{}", encode_path(file))
    } else {
        format!("{base}/{}/{}", encode_path(&folder), encode_path(file))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub notes: Option<String>,
    pub download_url: Option<String>,
    pub file_name: Option<String>,
    pub sha256: Option<String>,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        .user_agent(concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Fetch the manifest from the first reachable base URL.
fn fetch_index(timeout: Duration) -> Result<(UpdateIndex, &'static str), String> {
    let client = agent(timeout);
    let mut errors: Vec<String> = Vec::new();
    for base in UPDATE_BASE_URLS {
        let url = format!("{base}/index.json");
        match client.get(&url).call() {
            Ok(response) => {
                let mut body = String::new();
                match response.into_reader().read_to_string(&mut body) {
                    Ok(_) => match serde_json::from_str::<UpdateIndex>(&body) {
                        Ok(index) => return Ok((index, base)),
                        Err(error) => errors.push(format!("{url}: {error}")),
                    },
                    Err(error) => errors.push(format!("{url}: {error}")),
                }
            }
            Err(error) => errors.push(format!("{url}: {error}")),
        }
    }
    Err(errors.join("; "))
}

/// Compare dotted versions numerically, so `4.0.10` is newer than `4.0.9`.
fn version_parts(version: &str) -> Vec<u64> {
    version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

fn is_newer(candidate: &str, current: &str) -> bool {
    let mut candidate = version_parts(candidate);
    let mut current = version_parts(current);
    let length = candidate.len().max(current.len());
    candidate.resize(length, 0);
    current.resize(length, 0);
    candidate > current
}

/// Keep only the last path component so a manifest cannot write outside the
/// download folder.
fn safe_file_name(value: &str) -> String {
    Path::new(value)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "update-installer.exe".to_string())
}

/// Percent-encode a manifest path so installer names with spaces still work.
fn encode_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn sha256_of(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    let mut file = fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Ask the update folder whether a newer build exists.
#[tauri::command]
pub async fn check_for_update(app: tauri::AppHandle) -> Result<UpdateCheck, String> {
    let current = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let (index, base) = fetch_index(INDEX_TIMEOUT)?;
        let entry = index
            .apps
            .get(APP_KEY)
            .ok_or_else(|| format!("index.json has no \"{APP_KEY}\" entry"))?;
        let available = is_newer(&entry.version, &current);
        Ok(UpdateCheck {
            available,
            current_version: current.clone(),
            latest_version: entry.version.clone(),
            notes: entry
                .notes
                .clone()
                .filter(|text| !text.trim().is_empty()),
            download_url: available.then(|| entry_url(base, entry)),
            file_name: available.then(|| safe_file_name(&entry.file)),
            sha256: entry.sha256.clone().filter(|_| available),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Download the installer to the temp folder and verify its checksum.
#[tauri::command]
pub async fn download_update(
    url: String,
    file_name: String,
    sha256: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let folder = std::env::temp_dir()
            .join(env!("CARGO_PKG_NAME"))
            .join("updates");
        fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let destination = folder.join(safe_file_name(&file_name));

        let client = agent(DOWNLOAD_TIMEOUT);
        let response = client
            .get(&url)
            .call()
            .map_err(|error| format!("{url}: {error}"))?;
        let mut reader = response.into_reader();
        let mut file = fs::File::create(&destination)
            .map_err(|error| format!("{}: {error}", destination.display()))?;

        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = reader.read(&mut buffer).map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])
                .map_err(|error| error.to_string())?;
        }
        file.flush().map_err(|error| error.to_string())?;
        drop(file);

        if let Some(expected) = sha256.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
            let actual = sha256_of(&destination)?;
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = fs::remove_file(&destination);
                return Err(format!("checksum mismatch: expected {expected}, got {actual}"));
            }
        }

        Ok(destination.to_string_lossy().to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Start the downloaded installer and quit so it can replace this build.
#[tauri::command]
pub fn install_update(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let installer = PathBuf::from(&path);
    if !installer.is_file() {
        return Err(format!("installer not found: {path}"));
    }

    let is_msi = installer
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("msi"));

    let started = if is_msi {
        Command::new("msiexec").arg("/i").arg(&installer).spawn()
    } else {
        Command::new(&installer).spawn()
    };

    started.map_err(|error| format!("could not start {}: {error}", installer.display()))?;
    app.exit(0);
    Ok(())
}
