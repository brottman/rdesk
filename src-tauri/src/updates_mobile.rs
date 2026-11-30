//! Update commands for Android and iOS.
//!
//! Updating is a desktop story: the release asset is a Windows NSIS `.exe`, and
//! a phone installs its own build through the platform. These stubs keep the
//! command surface identical (so the shared frontend compiles and runs) while
//! never offering a download the device could not install. The real
//! implementation is `updates.rs`, compiled on desktop only.

use tauri::AppHandle;

use crate::update_check::UpdateCheck;

/// Nothing to offer: mobile builds are updated by the platform, not by rDesk.
#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> Result<UpdateCheck, String> {
    let current = app.package_info().version.to_string();
    Ok(UpdateCheck {
        available: false,
        current_version: current.clone(),
        latest_version: current,
        notes: None,
        download_url: None,
        file_name: None,
        sha256: None,
    })
}

/// Refuse rather than write an installer onto a device that cannot run it.
#[tauri::command]
pub async fn download_update(
    _app: AppHandle,
    _url: String,
    _file_name: String,
    _sha256: Option<String>,
) -> Result<String, String> {
    Err("rDesk updates are installed by this device's app store, not downloaded".to_string())
}

#[tauri::command]
pub fn install_update(_app: AppHandle, _path: String) -> Result<(), String> {
    Err("rDesk updates are installed by this device's app store, not downloaded".to_string())
}
