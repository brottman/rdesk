//! Update check.
//!
//! Drop an installer in the update folder on superheavy and the app notices on
//! its next start - there is no manifest to write and no publish step. The file
//! name carries the app and its version (`<app>-4.0.2.exe`), and nginx serves
//! the folder listing as JSON (`autoindex_format json`), so the app reads the
//! directory directly and picks the highest version that matches it.
//!
//! Two folders are looked in, in order: the shared root, then a folder named
//! after this app. Names that do not parse as `<app>-<version>.exe`
//! are ignored, so other files in the folder are harmless. An optional
//! `<installer>.sha256` sidecar next to a file turns on checksum checking for
//! that download.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Where the update folder is served from. Tried in order; the first that
/// answers with a listing wins, so a hostname that only resolves on some
/// networks still works (LAN name, LAN address, tailnet address).
const UPDATE_BASE_URLS: [&str; 3] = [
    "http://superheavy:8099",
    "http://192.168.4.20:8099",
    "http://100.96.135.26:8099",
];

/// Prefix a file name needs to be considered this app's build, and the folder
/// (inside the update folder) that is searched as a fallback.
const APP_KEY: &str = "rdesk";

const CHECK_TIMEOUT: Duration = Duration::from_secs(6);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// `ERROR_VIRUS_INFECTED`. Security software returns it when it refuses to
/// create, write, or start a file. The OS text ("the file contains a virus or
/// potentially unwanted software") reads like a real infection, so it is
/// translated before it reaches the UI.
const ERROR_VIRUS_INFECTED: i32 = 225;

/// One row of nginx's JSON directory listing.
#[derive(Debug, Deserialize)]
struct ListingEntry {
    name: String,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

/// A file in the update folder that names this app and a version.
#[derive(Debug, Clone)]
struct Candidate {
    version: String,
    file: String,
    /// Folder inside the update folder, empty for the shared root.
    folder: String,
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

/// URL of a folder listing. The trailing slash avoids a redirect.
fn folder_url(base: &str, folder: &str) -> String {
    if folder.is_empty() {
        format!("{base}/")
    } else {
        format!("{base}/{}/", encode_path(folder))
    }
}

fn installer_url(base: &str, candidate: &Candidate) -> String {
    if candidate.folder.is_empty() {
        format!("{base}/{}", encode_path(&candidate.file))
    } else {
        format!(
            "{base}/{}/{}",
            encode_path(&candidate.folder),
            encode_path(&candidate.file)
        )
    }
}

/// Read one folder listing. nginx answers with a JSON array of entries.
fn fetch_listing(
    client: &ureq::Agent,
    base: &str,
    folder: &str,
) -> Result<Vec<ListingEntry>, String> {
    let url = folder_url(base, folder);
    let response = client
        .get(&url)
        .call()
        .map_err(|error| format!("{url}: {error}"))?;
    let mut body = String::new();
    response
        .into_reader()
        .read_to_string(&mut body)
        .map_err(|error| format!("{url}: {error}"))?;
    serde_json::from_str::<Vec<ListingEntry>>(&body).map_err(|error| format!("{url}: {error}"))
}

/// Read this app's builds out of a listing. `<app>-<version>.exe` works, and so
/// does Tauri's default `<app>_4.0.2_x64-setup.exe` as long as the name starts
/// with the app key; only the leading dotted version is compared, the rest of
/// the name is ignored. Anything that does not start with the app key is skipped,
/// so other files in the folder are harmless.
fn parse_candidate(entry: &ListingEntry, folder: &str) -> Option<Candidate> {
    if entry.kind.as_deref() == Some("directory") {
        return None;
    }

    let path = Path::new(&entry.name);
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if extension != "exe" {
        return None;
    }

    let stem = path.file_stem()?.to_str()?;
    if !stem.get(..APP_KEY.len())?.eq_ignore_ascii_case(APP_KEY) {
        return None;
    }

    // Require a separator, so a name like `<app>2-1.0.0.exe` is not read as version 2.
    let rest = &stem[APP_KEY.len()..];
    let rest = rest
        .strip_prefix('-')
        .or_else(|| rest.strip_prefix('_'))
        .or_else(|| rest.strip_prefix(' '))?;
    let version: String = rest
        .trim_start_matches(['v', 'V'])
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '.')
        .collect();
    let version = version.trim_end_matches('.').to_string();
    if !version.chars().any(|character| character.is_ascii_digit()) {
        return None;
    }

    Some(Candidate {
        version,
        file: entry.name.clone(),
        folder: folder.to_string(),
    })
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

/// Pad so `4.0` and `4.0.0` compare equal instead of by length.
fn version_key(version: &str) -> Vec<u64> {
    let mut parts = version_parts(version);
    parts.resize(parts.len().max(4), 0);
    parts
}

fn is_newer(candidate: &str, current: &str) -> bool {
    version_key(candidate) > version_key(current)
}

/// Keep only the last path component so a listing cannot write outside the
/// download folder.
fn safe_file_name(value: &str) -> String {
    Path::new(value)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "update-installer.exe".to_string())
}

/// Percent-encode a path so names with spaces still work.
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

/// Highest version this app can see on one host, if any.
fn best_candidate(client: &ureq::Agent, base: &str) -> Result<Option<Candidate>, String> {
    let mut found: Vec<Candidate> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut reachable = false;

    for folder in ["", APP_KEY] {
        match fetch_listing(client, base, folder) {
            Ok(entries) => {
                reachable = true;
                found.extend(
                    entries
                        .iter()
                        .filter_map(|entry| parse_candidate(entry, folder)),
                );
            }
            Err(error) => errors.push(error),
        }
    }

    if !reachable {
        return Err(errors.join("; "));
    }

    Ok(found
        .into_iter()
        .max_by(|left, right| version_key(&left.version).cmp(&version_key(&right.version))))
}

/// Optional `<installer>.sha256` next to the installer. Absent means no check.
fn fetch_sidecar(client: &ureq::Agent, base: &str, candidate: &Candidate) -> Option<String> {
    let url = format!("{}.sha256", installer_url(base, candidate));
    let response = client.get(&url).call().ok()?;
    let mut body = String::new();
    response.into_reader().read_to_string(&mut body).ok()?;
    let token = body
        .split(|character: char| character.is_whitespace() || character == '*')
        .find(|part| !part.is_empty())?;
    (token.len() == 64 && token.chars().all(|character| character.is_ascii_hexdigit()))
        .then(|| token.to_string())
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

    // `finalize()` returns a generic-array type that has no hex formatting, so
    // encode the bytes by hand (works for sha2 0.10 and 0.11 alike).
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        hex.push_str(&format!("{byte:02x}"));
    }
    Ok(hex)
}

/// Ask the update folder whether a newer build exists.
#[tauri::command]
pub async fn check_for_update(app: tauri::AppHandle) -> Result<UpdateCheck, String> {
    let current = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let client = agent(CHECK_TIMEOUT);
        let mut errors: Vec<String> = Vec::new();
        let mut seen = false;

        for base in UPDATE_BASE_URLS {
            match best_candidate(&client, base) {
                Ok(Some(candidate)) => {
                    let available = is_newer(&candidate.version, &current);
                    return Ok(UpdateCheck {
                        available,
                        current_version: current.clone(),
                        latest_version: candidate.version.clone(),
                        notes: None,
                        download_url: available.then(|| installer_url(base, &candidate)),
                        file_name: available.then(|| safe_file_name(&candidate.file)),
                        sha256: if available {
                            fetch_sidecar(&client, base, &candidate)
                        } else {
                            None
                        },
                    });
                }
                // Reachable but nothing for this app: a later host may still
                // have a newer build, so keep looking.
                Ok(None) => seen = true,
                Err(error) => errors.push(error),
            }
        }

        if !seen {
            return Err(format!(
                "no update folder reachable: {}",
                errors.join("; ")
            ));
        }

        Ok(UpdateCheck {
            available: false,
            current_version: current.clone(),
            latest_version: current,
            notes: None,
            download_url: None,
            file_name: None,
            sha256: None,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Where downloaded installers are kept. This sits in the app's local data
/// folder instead of `%TEMP%`: starting an unsigned setup out of the temp
/// folder matches a common security-software heuristic, and on some machines
/// that comes back as `ERROR_VIRUS_INFECTED` even though the download is fine.
fn update_folder(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("Could not resolve the app data directory: {error}"))?;
    Ok(dir.join("updates"))
}

/// Turn a blocked-file error into something a person can act on. Every other
/// I/O error keeps the previous `path: error` shape.
fn io_error(action: &str, path: &Path, error: std::io::Error, url: Option<&str>) -> String {
    if error.raw_os_error() != Some(ERROR_VIRUS_INFECTED) {
        return format!("{}: {error}", path.display());
    }

    let mut message = format!(
        "Windows security software blocked the update installer at {} while {action} \
         (error 225, ERROR_VIRUS_INFECTED). This is normally a false positive on an \
         unsigned build, not a bad download: allow the file in your antivirus and try again",
        path.display()
    );

    match url {
        Some(url) => message.push_str(&format!(". You can also install it by hand from {url}.")),
        None => message.push('.'),
    }

    message
}

/// Drop installers left by earlier versions once a newer one is safely on
/// disk, keeping the file just downloaded. Failures are ignored: a leftover
/// file is harmless and the folder is retried on the next update.
fn prune_installers(folder: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || !path.is_file() {
            continue;
        }
        let is_installer = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                let extension = extension.to_ascii_lowercase();
                extension == "exe" || extension == "sha256"
            });
        if is_installer {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Download the installer into the app data folder and verify its checksum.
#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    url: String,
    file_name: String,
    sha256: Option<String>,
) -> Result<String, String> {
    let folder = update_folder(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let destination = folder.join(safe_file_name(&file_name));

        let client = agent(DOWNLOAD_TIMEOUT);
        let response = client
            .get(&url)
            .call()
            .map_err(|error| format!("{url}: {error}"))?;
        let mut reader = response.into_reader();
        let mut file = fs::File::create(&destination).map_err(|error| {
            io_error("creating the file", &destination, error, Some(&url))
        })?;

        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = reader.read(&mut buffer).map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])
                .map_err(|error| io_error("writing the file", &destination, error, Some(&url)))?;
        }
        file.flush()
            .map_err(|error| io_error("writing the file", &destination, error, Some(&url)))?;
        drop(file);

        if let Some(expected) = sha256.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
            let actual = sha256_of(&destination)?;
            if !actual.eq_ignore_ascii_case(expected) {
                let _ = fs::remove_file(&destination);
                return Err(format!("checksum mismatch: expected {expected}, got {actual}"));
            }
        }

        prune_installers(&folder, &destination);
        Ok(destination.to_string_lossy().to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Start the downloaded installer and quit so it can replace this build.
///
/// The NSIS setup runs in silent update mode: `/S` skips every wizard page,
/// `/UPDATE` installs over the existing copy without uninstalling it (so
/// shortcuts and app data stay), and `/R` starts the new build again when the
/// installer finishes. The app exits immediately; the installer's Restart
/// Manager waits for this process before replacing the executable.
///
/// The bundle is per-machine, so the setup manifest requires administrator
/// rights. `CreateProcess` (what `Command` uses) refuses such a binary with
/// `ERROR_ELEVATION_REQUIRED` (740) when the app is not elevated. Going through
/// the shell with the `runas` verb shows the normal Windows elevation prompt;
/// the installer then relaunches the new build as the signed-in user.
#[cfg(windows)]
fn launch_installer(installer: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    let file = wide(installer.as_os_str());
    let verb = wide(std::ffi::OsStr::new("runas"));
    let parameters = wide(std::ffi::OsStr::new("/S /UPDATE /R"));

    // ShellExecuteW returns a value greater than 32 on success and a shell
    // error code otherwise; 1223 is ERROR_CANCELLED from the elevation prompt.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            parameters.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;

    match result {
        0 => Err(format!(
            "could not start {}: the shell ran out of memory",
            installer.display()
        )),
        5 => Err(format!(
            "Windows denied access while starting {}. Approve the update when the \
             elevation prompt appears.",
            installer.display()
        )),
        1223 => Err("The update was cancelled at the Windows elevation prompt.".to_string()),
        code if code <= 32 => Err(format!(
            "could not start {}: shell error {code}",
            installer.display()
        )),
        _ => Ok(()),
    }
}

#[cfg(not(windows))]
fn launch_installer(installer: &Path) -> Result<(), String> {
    Command::new(installer)
        .args(["/S", "/UPDATE", "/R"])
        .spawn()
        .map(|_| ())
        .map_err(|error| io_error("starting it", installer, error, None))
}

#[tauri::command]
pub fn install_update(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let installer = PathBuf::from(&path);
    if !installer.is_file() {
        return Err(format!("installer not found: {path}"));
    }

    launch_installer(&installer)?;
    app.exit(0);
    Ok(())
}
