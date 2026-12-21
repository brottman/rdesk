//! Self-updater for the desktop build.
//!
//! Ask the public GitHub releases API for the
//! newest published release with a rDesk installer, compare versions, download
//! the installer into the app data folder, verify its SHA-256, and launch it in
//! silent update mode. Desktop self-updates relaunch the app (`/R`); host
//! updates install and restart the service without opening the host GUI. On
//! Windows the installed SYSTEM service can apply the update itself (the app
//! routes through `ServiceClient::install_update_now` first); otherwise the
//! installer elevates through ShellExecute `runas`.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rdesk_core::updates::{best_candidate, digest_sha256, is_newer, Candidate, Release};

const GITHUB_REPO: &str = "brottman/rdesk";
const RELEASES_PER_PAGE: usize = 30;
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const ERROR_VIRUS_INFECTED: i32 = 225;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub notes: Option<String>,
    pub download_url: Option<String>,
    pub file_name: Option<String>,
    pub sha256: Option<String>,
}

pub fn current_version() -> String {
    rdesk_core::APP_VERSION.to_string()
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        .user_agent(concat!("rdesk/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn fetch_releases(client: &ureq::Agent) -> Result<Vec<Release>, String> {
    let url =
        format!("https://api.github.com/repos/{GITHUB_REPO}/releases?per_page={RELEASES_PER_PAGE}");
    let response = client
        .get(&url)
        .call()
        .map_err(|error| format!("github.com/{GITHUB_REPO}: {error}"))?;
    let mut body = String::new();
    response
        .into_reader()
        .read_to_string(&mut body)
        .map_err(|error| format!("github.com/{GITHUB_REPO}: {error}"))?;
    serde_json::from_str::<Vec<Release>>(&body)
        .map_err(|error| format!("github.com/{GITHUB_REPO}: unexpected response: {error}"))
}

fn safe_file_name(value: &str) -> String {
    value
        .rsplit(['/', '\\'])
        .next()
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .map(str::to_string)
        .unwrap_or_else(|| "update-installer.exe".to_string())
}

fn fetch_sidecar(client: &ureq::Agent, candidate: &Candidate) -> Option<String> {
    let url = format!("{}.sha256", candidate.download_url);
    let response = client.get(&url).call().ok()?;
    let mut body = String::new();
    response.into_reader().read_to_string(&mut body).ok()?;
    let token = body
        .split(|character: char| character.is_whitespace() || character == '*')
        .find(|part| !part.is_empty())?;
    digest_sha256(Some(token))
}

fn sha256_of(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;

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
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Ask GitHub whether a newer release exists. Blocking; run from a background
/// thread so the egui event loop never stalls on the network.
pub fn check_for_update() -> Result<UpdateCheck, String> {
    let current = current_version();
    let client = agent(CHECK_TIMEOUT);
    let releases = fetch_releases(&client)?;
    let Some(candidate) = best_candidate(&releases) else {
        return Ok(UpdateCheck {
            available: false,
            current_version: current.clone(),
            latest_version: current,
            notes: None,
            download_url: None,
            file_name: None,
            sha256: None,
        });
    };
    let available = is_newer(&candidate.version, &current);
    if !available {
        return Ok(UpdateCheck {
            available,
            current_version: current,
            latest_version: candidate.version,
            notes: None,
            download_url: None,
            file_name: None,
            sha256: None,
        });
    }
    let sha256 = candidate
        .sha256
        .clone()
        .or_else(|| fetch_sidecar(&client, &candidate));
    Ok(UpdateCheck {
        available,
        current_version: current,
        latest_version: candidate.version.clone(),
        notes: candidate.notes.clone(),
        download_url: Some(candidate.download_url.clone()),
        file_name: Some(safe_file_name(&candidate.file)),
        sha256,
    })
}

/// Latest published release version, without prompting an install.
pub fn latest_published_version() -> Result<String, String> {
    Ok(check_for_update()?.latest_version)
}

/// Check GitHub, download and verify the newest installer, then start it.
/// Used by the authenticated viewer's one-click remote host update request.
pub fn install_remote_update() -> Result<String, String> {
    let check = check_for_update()?;
    if !check.available {
        return Err(format!(
            "rDesk {} is already up to date",
            check.current_version
        ));
    }
    download_and_install(&check, false)?;
    Ok(format!("Installing rDesk {}", check.latest_version))
}

pub fn update_folder() -> Result<PathBuf, String> {
    let config = crate::config::config_path();
    let base = config
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    Ok(base.join("updates"))
}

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
pub fn download_update(check: &UpdateCheck) -> Result<PathBuf, String> {
    let url = check
        .download_url
        .clone()
        .ok_or_else(|| "This release has no installer to download.".to_string())?;
    let file_name = safe_file_name(check.file_name.as_deref().unwrap_or("rdesk-setup.exe"));
    let folder = update_folder()?;
    fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let destination = folder.join(file_name);
    let client = agent(DOWNLOAD_TIMEOUT);
    let response = client
        .get(&url)
        .call()
        .map_err(|error| format!("{url}: {error}"))?;
    let mut reader = response.into_reader();
    let mut file = fs::File::create(&destination)
        .map_err(|error| io_error("creating the file", &destination, error, Some(&url)))?;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])
            .map_err(|error| io_error("writing the file", &destination, error, Some(&url)))?;
    }
    file.flush()
        .map_err(|error| io_error("flushing the file", &destination, error, Some(&url)))?;
    drop(file);
    if let Some(expected) = check
        .sha256
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let actual = sha256_of(&destination)?;
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&destination);
            return Err(format!(
                "checksum mismatch: expected {expected}, got {actual}"
            ));
        }
    }
    prune_installers(&folder, &destination);
    Ok(destination)
}

#[cfg(any(windows, test))]
fn installer_parameters(relaunch: bool) -> &'static str {
    if relaunch {
        "/S /UPDATE /R"
    } else {
        "/S /UPDATE"
    }
}

/// Start the downloaded installer in silent update mode. `relaunch` controls
/// whether the installer starts the GUI again after replacing the binaries;
/// host updates leave it off so the service host stays headless.
#[cfg(windows)]
pub fn launch_installer(installer: &Path, relaunch: bool) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }
    let file = wide(installer.as_os_str());
    let verb = wide(std::ffi::OsStr::new("runas"));
    let parameters = wide(std::ffi::OsStr::new(installer_parameters(relaunch)));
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
            "Windows denied access while starting {}. Approve the update when the elevation prompt appears.",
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
pub fn launch_installer(_installer: &Path, _relaunch: bool) -> Result<(), String> {
    Err(
        "Automatic updates are only available on Windows. On Linux, rebuild the AppImage with scripts/build-appimage.sh or update through your package manager."
            .to_string(),
    )
}

/// Download, verify, and start the update in one blocking call.
pub fn download_and_install(check: &UpdateCheck, relaunch: bool) -> Result<PathBuf, String> {
    let path = download_update(check)?;
    launch_installer(&path, relaunch)?;
    Ok(path)
}

/// Desktop self-update: install and relaunch the GUI afterwards.
pub fn download_and_launch(check: &UpdateCheck) -> Result<PathBuf, String> {
    download_and_install(check, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_updates_do_not_relaunch_the_gui() {
        assert_eq!(installer_parameters(false), "/S /UPDATE");
        assert_eq!(installer_parameters(true), "/S /UPDATE /R");
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(
            safe_file_name("C:\\temp\\rdesk-1.2.3.exe"),
            "rdesk-1.2.3.exe"
        );
        assert_eq!(safe_file_name("../../evil.exe"), "evil.exe");
        assert_eq!(safe_file_name(""), "update-installer.exe");
    }

    #[test]
    fn checksums_are_lowercase_hex() {
        let dir = std::env::temp_dir().join(format!("rdesk-update-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("payload.bin");
        fs::write(&path, b"abc").expect("write");
        let hash = sha256_of(&path).expect("hash");
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = fs::remove_dir_all(dir);
    }
}
