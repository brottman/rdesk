//! Manual update runner for the Windows service.
//!
//! The service no longer polls GitHub on its own. When the UI, tray, or an
//! authenticated viewer explicitly requests an update, this task fetches the
//! newest release, downloads the installer, verifies its SHA-256, and launches
//! it silently (`/S /UPDATE`) as SYSTEM — no elevation prompt and no GUI
//! relaunch. The installer's hooks stop this service process and start the new
//! one, so after a successful apply this loop simply ends with the process.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

use rdesk_core::updates::{best_candidate, digest_sha256, is_newer, Candidate, Release};

use crate::log;
use crate::ui::{UiHub, UpdateWake};

const GITHUB_REPO: &str = "brottman/rdesk";

pub async fn run(
    cancel: CancellationToken,
    _hub: Arc<UiHub>,
    data_dir: PathBuf,
    mut wake_rx: UnboundedReceiver<UpdateWake>,
) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            wake = wake_rx.recv() => {
                let Some(UpdateWake::Manual) = wake else { break };
                if let Err(err) = cycle(&cancel, &data_dir).await {
                    log::write(format!("update: {err}"));
                }
            }
        }
    }
    log::write("update loop stopped");
}

async fn cycle(cancel: &CancellationToken, data_dir: &Path) -> Result<(), String> {
    let dir = data_dir.to_path_buf();
    let downloaded = tokio::task::spawn_blocking(move || check_and_download(&dir))
        .await
        .map_err(|err| format!("update check task failed: {err}"))?;
    let Some(installer) = downloaded else {
        return Ok(());
    };
    if cancel.is_cancelled() {
        return Ok(());
    }

    log::write(format!("update: applying {}", installer.display()));
    std::process::Command::new(&installer)
        .args(["/S", "/UPDATE"])
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", installer.display()))?;
    Ok(())
}

/// Fetch the newest release, download its installer if newer than the
/// running build, and verify the SHA-256. Returns the installer path.
/// Blocking; call via `spawn_blocking`.
fn check_and_download(data_dir: &Path) -> Option<PathBuf> {
    let client = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("rdesk-service/", env!("CARGO_PKG_VERSION")))
        .build();
    let url = format!(
        "https://api.github.com/repos/{GITHUB_REPO}/releases?per_page=30"
    );
    let mut response = match client.get(&url).call() {
        Ok(response) => response,
        Err(err) => {
            log::write(format!("update: could not list releases: {err}"));
            return None;
        }
    };
    let mut body = String::new();
    if let Err(err) = response.into_reader().read_to_string(&mut body) {
        log::write(format!("update: could not read releases: {err}"));
        return None;
    }
    let releases: Vec<Release> = match serde_json::from_str(&body) {
        Ok(releases) => releases,
        Err(err) => {
            log::write(format!("update: unexpected releases response: {err}"));
            return None;
        }
    };
    let candidate = best_candidate(&releases)?;
    if !is_newer(&candidate.version, rdesk_core::APP_VERSION) {
        return None;
    }
    log::write(format!(
        "update: version {} available (running {})",
        candidate.version,
        rdesk_core::APP_VERSION
    ));

    let expected = candidate
        .sha256
        .clone()
        .or_else(|| fetch_sidecar(&client, &candidate));
    let Some(expected) = expected else {
        // The publisher always uploads a sidecar and GitHub reports a
        // digest; refuse to run an unverified installer as SYSTEM.
        log::write("update: no checksum available; refusing to apply");
        return None;
    };

    let updates_dir = data_dir.join("updates");
    if let Err(err) = std::fs::create_dir_all(&updates_dir) {
        log::write(format!("update: cannot create {}: {err}", updates_dir.display()));
        return None;
    }
    let file_name = Path::new(&candidate.file)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "update-installer.exe".to_string());
    let dest = updates_dir.join(&file_name);
    if dest.exists() && sha256_file(&dest).as_deref() == Some(expected.as_str()) {
        log::write("update: installer already downloaded and verified");
        return Some(dest);
    }

    let mut response = match client.get(&candidate.download_url).call() {
        Ok(response) => response,
        Err(err) => {
            log::write(format!("update: download failed: {err}"));
            return None;
        }
    };
    let tmp = updates_dir.join(format!("{file_name}.tmp"));
    {
        let mut file = match std::fs::File::create(&tmp) {
            Ok(file) => file,
            Err(err) => {
                log::write(format!("update: cannot create {}: {err}", tmp.display()));
                return None;
            }
        };
        if let Err(err) = std::io::copy(&mut response.into_reader(), &mut file) {
            log::write(format!("update: download failed: {err}"));
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
    }
    if sha256_file(&tmp).as_deref() != Some(expected.as_str()) {
        log::write("update: checksum mismatch; discarding download");
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if dest.exists() {
        let _ = std::fs::remove_file(&dest);
    }
    if let Err(err) = std::fs::rename(&tmp, &dest) {
        log::write(format!("update: cannot install download as {}: {err}", dest.display()));
        return None;
    }
    log::write(format!("update: downloaded {}", dest.display()));
    Some(dest)
}

fn fetch_sidecar(client: &ureq::Agent, candidate: &Candidate) -> Option<String> {
    let mut response = client.get(&format!("{}.sha256", candidate.download_url)).call().ok()?;
    let mut body = String::new();
    response.into_reader().read_to_string(&mut body).ok()?;
    let token = body
        .split(|character: char| character.is_whitespace() || character == '*')
        .find(|part| !part.is_empty())?;
    digest_sha256(Some(token))
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    Some(hex)
}
