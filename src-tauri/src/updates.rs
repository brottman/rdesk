//! Update check.
//!
//! Every release is a GitHub release on `brottman/rdesk`. The app asks the
//! public releases API for the newest published release that carries an
//! installer, compares its version with the running build, and offers it in the
//! UI. There is nothing to host and no listing to maintain: publishing a
//! release (see `scripts/publish-update.ps1`) is all it takes.
//!
//! The installer asset is named `<app>-<version>.exe`. GitHub reports a SHA-256
//! `digest` for uploaded assets, and an optional `<installer>.sha256` sidecar
//! next to it is used as a fallback, so a download is checked before it runs.

use serde::Deserialize;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;
use std::time::Duration;
use tauri::{AppHandle, Manager};

use crate::update_check::UpdateCheck;

/// Public repository whose releases carry the installers. The repository has to
/// stay public: the check is unauthenticated and the app ships no token.
const GITHUB_REPO: &str = "brottman/rdesk";

/// How many releases one page of the API returns. Newest first, so this covers
/// far more history than any client needs to look through.
const RELEASES_PER_PAGE: usize = 30;

/// Prefix an installer asset name needs to be considered this app's build.
const APP_KEY: &str = "rdesk";

/// How much of a release body the update prompt shows. Release notes are
/// client-supplied text from the repository owner, but a huge body should not
/// end up in the prompt verbatim.
const NOTES_LIMIT: usize = 4000;

const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// `ERROR_VIRUS_INFECTED`. Security software returns it when it refuses to
/// create, write, or start a file. The OS text ("the file contains a virus or
/// potentially unwanted software") reads like a real infection, so it is
/// translated before it reaches the UI.
const ERROR_VIRUS_INFECTED: i32 = 225;

/// One GitHub release, reduced to the fields the updater reads.
#[derive(Debug, Deserialize)]
struct Release {
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// One uploaded release asset.
#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// `sha256:<hex>` when GitHub computed one for the upload.
    #[serde(default)]
    digest: Option<String>,
}

/// An installer found in a release.
#[derive(Debug, Clone)]
struct Candidate {
    version: String,
    file: String,
    download_url: String,
    /// Checksum reported by GitHub, or from a `.sha256` sidecar afterwards.
    sha256: Option<String>,
    notes: Option<String>,
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        // GitHub rejects API requests without a User-Agent.
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
}

/// Read the newest page of releases. Drafts are private to the publisher, so
/// they are skipped; prereleases are skipped too, because a copy only moves
/// forward to a build the publisher called final.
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

/// Version in an `<app>-<version>.exe` name. Tauri's default
/// `<app>_4.0.2_x64-setup.exe` works too as long as the name starts with the app
/// key; only the leading dotted version is read and the rest is ignored.
fn installer_version(name: &str) -> Option<String> {
    let path = Path::new(name);
    if !path.extension()?.to_str()?.eq_ignore_ascii_case("exe") {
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

    Some(version)
}

/// `sha256:<hex>` from GitHub's asset digest, if it carries one.
fn digest_sha256(digest: Option<&str>) -> Option<String> {
    let value = digest?.trim();
    let hex = value.strip_prefix("sha256:").unwrap_or(value);
    (hex.len() == 64 && hex.chars().all(|character| character.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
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

/// Keep only the last path component so a URL cannot write outside the
/// download folder.
fn safe_file_name(value: &str) -> String {
    Path::new(value)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "update-installer.exe".to_string())
}

/// Highest published installer across the releases, if any.
fn best_candidate(releases: &[Release]) -> Option<Candidate> {
    releases
        .iter()
        .filter(|release| !release.draft && !release.prerelease)
        .flat_map(|release| {
            release.assets.iter().filter_map(|asset| {
                Some(Candidate {
                    version: installer_version(&asset.name)?,
                    file: asset.name.clone(),
                    download_url: asset.browser_download_url.clone(),
                    sha256: digest_sha256(asset.digest.as_deref()),
                    notes: release
                        .body
                        .as_deref()
                        .map(str::trim)
                        .filter(|body| !body.is_empty())
                        // Release bodies can be long; the prompt shows the text as-is.
                        .map(|body| body.chars().take(NOTES_LIMIT).collect()),
                })
            })
        })
        .max_by(|left, right| version_key(&left.version).cmp(&version_key(&right.version)))
}

/// Optional `<installer>.sha256` sidecar next to the asset. Absent means no check.
fn fetch_sidecar(client: &ureq::Agent, candidate: &Candidate) -> Option<String> {
    let url = format!("{}.sha256", candidate.download_url);
    let response = client.get(&url).call().ok()?;
    let mut body = String::new();
    response.into_reader().read_to_string(&mut body).ok()?;
    let token = body
        .split(|character: char| character.is_whitespace() || character == '*')
        .find(|part| !part.is_empty())?;
    (token.len() == 64 && token.chars().all(|character| character.is_ascii_hexdigit()))
        .then(|| token.to_ascii_lowercase())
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

/// Ask GitHub whether a newer release exists.
///
/// Updating is a desktop story: the release asset is a Windows NSIS `.exe`.
/// Mobile builds get their updates from the platform's package manager, so they
/// report "nothing to do" instead of offering a download they could not install.
#[tauri::command]
pub async fn check_for_update(app: tauri::AppHandle) -> Result<UpdateCheck, String> {
    let current = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let client = agent(CHECK_TIMEOUT);
        let releases = fetch_releases(&client)?;

        let Some(candidate) = best_candidate(&releases) else {
            // Reachable, but nothing published for this app yet.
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
                current_version: current.clone(),
                latest_version: candidate.version,
                notes: None,
                download_url: None,
                file_name: None,
                sha256: None,
            });
        }

        Ok(UpdateCheck {
            available,
            current_version: current.clone(),
            latest_version: candidate.version.clone(),
            notes: candidate.notes.clone(),
            download_url: Some(candidate.download_url.clone()),
            file_name: Some(safe_file_name(&candidate.file)),
            sha256: candidate
                .sha256
                .clone()
                .or_else(|| fetch_sidecar(&client, &candidate)),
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

        if let Some(expected) = sha256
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

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, digest: Option<&str>) -> Asset {
        Asset {
            name: name.to_string(),
            browser_download_url: format!("https://example.invalid/{name}"),
            digest: digest.map(str::to_string),
        }
    }

    fn release(tag: &str, assets: Vec<Asset>) -> Release {
        Release {
            body: Some(format!("notes for {tag}")),
            draft: false,
            prerelease: false,
            assets,
        }
    }

    #[test]
    fn installer_versions_are_read_from_asset_names() {
        assert_eq!(
            installer_version("rdesk-0.3.18.exe").as_deref(),
            Some("0.3.18")
        );
        assert_eq!(
            installer_version("rdesk_0.3.18_x64-setup.exe").as_deref(),
            Some("0.3.18")
        );
        // The version stops at the first non-numeric character.
        assert_eq!(
            installer_version("RDESK-1.2.3-x64.exe").as_deref(),
            Some("1.2.3")
        );
        // The app key needs a separator, and the file has to be an installer.
        assert_eq!(installer_version("rdesk2-1.0.0.exe"), None);
        assert_eq!(installer_version("rdesk-0.3.18.msi"), None);
        assert_eq!(installer_version("rdesk-0.3.18.exe.sha256"), None);
        assert_eq!(installer_version("rterminal-0.3.18.exe"), None);
        assert_eq!(installer_version("rdesk-.exe"), None);
    }

    #[test]
    fn newest_installer_wins_across_releases() {
        let releases = vec![
            release("v0.3.18", vec![asset("rdesk-0.3.18.exe", None)]),
            release("v0.3.9", vec![asset("rdesk-0.3.9.exe", None)]),
            release("v0.4.0", vec![asset("rdesk-0.4.0.exe", None)]),
        ];
        assert_eq!(
            best_candidate(&releases).map(|found| found.version),
            Some("0.4.0".to_string())
        );
    }

    #[test]
    fn drafts_prereleases_and_other_apps_are_skipped() {
        let mut draft = release("v9.9.9", vec![asset("rdesk-9.9.9.exe", None)]);
        draft.draft = true;
        let mut beta = release("v8.8.8", vec![asset("rdesk-8.8.8.exe", None)]);
        beta.prerelease = true;
        let releases = vec![
            draft,
            beta,
            release("v0.3.18", vec![asset("rdesk-0.3.18.exe", None)]),
            release("v0.3.17", vec![asset("rterminal-0.3.17.exe", None)]),
        ];
        assert_eq!(
            best_candidate(&releases).map(|found| found.version),
            Some("0.3.18".to_string())
        );
    }

    #[test]
    fn github_digest_is_used_when_present() {
        let hex = "a".repeat(64);
        let digest = format!("sha256:{hex}");
        assert_eq!(digest_sha256(Some(&digest)), Some(hex.clone()));
        assert_eq!(digest_sha256(Some(&hex)), Some(hex.clone()));
        assert_eq!(digest_sha256(Some("md5:abc")), None);
        assert_eq!(digest_sha256(None), None);
    }

    #[test]
    fn release_notes_travel_with_the_candidate() {
        let releases = vec![release("v0.3.18", vec![asset("rdesk-0.3.18.exe", None)])];
        let found = best_candidate(&releases).expect("a candidate");
        assert_eq!(found.notes.as_deref(), Some("notes for v0.3.18"));
        assert_eq!(found.file, "rdesk-0.3.18.exe");
    }

    #[test]
    fn release_notes_are_bounded() {
        let mut long = release("v0.3.19", vec![asset("rdesk-0.3.19.exe", None)]);
        long.body = Some("x".repeat(NOTES_LIMIT * 2));
        let found = best_candidate(&[long]).expect("a candidate");
        assert_eq!(found.notes.map(|notes| notes.len()), Some(NOTES_LIMIT));
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.3.18", "0.3.9"));
        assert!(is_newer("0.4", "0.3.18"));
        assert!(!is_newer("0.3.18", "0.3.18"));
        assert!(!is_newer("0.3.17", "0.3.18"));
    }

    /// Hits the real API, so it needs network access. Run with `--ignored`.
    /// Uses ripgrep's releases: public, actively tagged, and shaped like ours.
    #[test]
    #[ignore = "requires network access to api.github.com"]
    fn live_github_releases_parse() {
        let client = agent(CHECK_TIMEOUT);
        let url = "https://api.github.com/repos/BurntSushi/ripgrep/releases?per_page=5";
        let response = client.get(url).call().expect("releases request");
        let mut body = String::new();
        response
            .into_reader()
            .read_to_string(&mut body)
            .expect("release body");
        let releases: Vec<Release> = serde_json::from_str(&body).expect("release json");
        assert!(!releases.is_empty());

        // Download URLs point at GitHub's asset host and a digest is present on
        // modern uploads. GitHub only started recording them recently, which is
        // why the updater still falls back to a `.sha256` sidecar asset.
        let mut checked = 0;
        let mut digested = 0;
        for asset in releases.iter().flat_map(|release| &release.assets) {
            assert!(asset.browser_download_url.contains("github.com"));
            if digest_sha256(asset.digest.as_deref()).is_some() {
                digested += 1;
            }
            checked += 1;
        }
        assert!(checked > 0);
        assert!(digested > 0);
        assert!(releases
            .iter()
            .any(|release| !release.draft && !release.prerelease));

        // An installer named the way the publisher names ours parses to the tag's version.
        let raw: serde_json::Value = serde_json::from_str(&body).expect("release json");
        let tag = raw[0]["tag_name"]
            .as_str()
            .expect("a tag name")
            .trim_start_matches(['v', 'V']);
        assert_eq!(
            installer_version(&format!("rdesk-{tag}.exe")).as_deref(),
            Some(tag)
        );
    }
}
