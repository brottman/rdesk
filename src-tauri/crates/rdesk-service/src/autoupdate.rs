//! Automatic updates, run by the service as SYSTEM.
//!
//! The service polls GitHub releases, downloads the newest installer,
//! verifies its SHA-256, and launches it silently (`/S /UPDATE /R`) — no
//! elevation prompt, because a LocalSystem process already has the rights
//! the per-machine setup requires. Automatic cycles wait until no remote
//! session is active; a manual request from the UI applies immediately.
//! The installer's hooks stop this service process and start the new one,
//! so after a successful apply this loop simply ends with the process.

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
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const IDLE_POLL_INTERVAL: Duration = Duration::from_secs(15);

pub async fn run(
    cancel: CancellationToken,
    hub: Arc<UiHub>,
    data_dir: PathBuf,
    mut wake_rx: UnboundedReceiver<UpdateWake>,
) {
    let mut delay = FIRST_CHECK_DELAY;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            wake = wake_rx.recv() => {
                let Some(wake) = wake else { break };
                let manual = matches!(wake, UpdateWake::Manual);
                if let Err(err) = cycle(&cancel, &hub, &data_dir, manual).await {
                    log::write(format!("auto-update: {err}"));
                }
            }
            _ = tokio::time::sleep(delay) => {
                if let Err(err) = cycle(&cancel, &hub, &data_dir, false).await {
                    log::write(format!("auto-update: {err}"));
                }
            }
        }
        delay = CHECK_INTERVAL;
    }
    log::write("auto-update loop stopped");
}

async fn cycle(
    cancel: &CancellationToken,
    hub: &Arc<UiHub>,
    data_dir: &Path,
    manual: bool,
) -> Result<(), String> {
    if !manual && !hub.config().auto_update {
        return Ok(());
    }
    let dir = data_dir.to_path_buf();
    let downloaded = tokio::task::spawn_blocking(move || check_and_download(&dir))
        .await
        .map_err(|err| format!("update check task failed: {err}"))?;
    let Some(installer) = downloaded else {
        return Ok(());
    };

    if !manual {
        // Never interrupt a live remote session; retry on the next poll.
        loop {
            if cancel.is_cancelled() {
                return Ok(());
            }
            if !hub.config().auto_update {
                log::write("auto-update: disabled before applying; deferring");
                return Ok(());
            }
            if !hub.status().session_active {
                break;
            }
            tokio::time::sleep(IDLE_POLL_INTERVAL).await;
        }
    }

    log::write(format!(
        "auto-update: applying {}",
        installer.display()
    ));
    std::process::Command::new(&installer)
        .args(["/S", "/UPDATE", "/R"])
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
            log::write(format!("auto-update: could not list releases: {err}"));
            return None;
        }
    };
    let mut body = String::new();
    if let Err(err) = response.into_reader().read_to_string(&mut body) {
        log::write(format!("auto-update: could not read releases: {err}"));
        return None;
    }
    let releases: Vec<Release> = match serde_json::from_str(&body) {
        Ok(releases) => releases,
        Err(err) => {
            log::write(format!("auto-update: unexpected releases response: {err}"));
            return None;
        }
    };
    let candidate = best_candidate(&releases)?;
    if !is_newer(&candidate.version, rdesk_core::APP_VERSION) {
        return None;
    }
    log::write(format!(
        "auto-update: version {} available (running {})",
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
        log::write("auto-update: no checksum available; refusing to apply");
        return None;
    };

    let updates_dir = data_dir.join("updates");
    if let Err(err) = std::fs::create_dir_all(&updates_dir) {
        log::write(format!("auto-update: cannot create {}: {err}", updates_dir.display()));
        return None;
    }
    let file_name = Path::new(&candidate.file)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "update-installer.exe".to_string());
    let dest = updates_dir.join(&file_name);
    if dest.exists() && sha256_file(&dest).as_deref() == Some(expected.as_str()) {
        log::write("auto-update: installer already downloaded and verified");
        return Some(dest);
    }

    let mut response = match client.get(&candidate.download_url).call() {
        Ok(response) => response,
        Err(err) => {
            log::write(format!("auto-update: download failed: {err}"));
            return None;
        }
    };
    let tmp = updates_dir.join(format!("{file_name}.tmp"));
    {
        let mut file = match std::fs::File::create(&tmp) {
            Ok(file) => file,
            Err(err) => {
                log::write(format!("auto-update: cannot create {}: {err}", tmp.display()));
                return None;
            }
        };
        if let Err(err) = std::io::copy(&mut response.into_reader(), &mut file) {
            log::write(format!("auto-update: download failed: {err}"));
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
    }
    if sha256_file(&tmp).as_deref() != Some(expected.as_str()) {
        log::write("auto-update: checksum mismatch; discarding download");
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if dest.exists() {
        let _ = std::fs::remove_file(&dest);
    }
    if let Err(err) = std::fs::rename(&tmp, &dest) {
        log::write(format!("auto-update: cannot install download as {}: {err}", dest.display()));
        return None;
    }
    log::write(format!("auto-update: downloaded {}", dest.display()));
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
