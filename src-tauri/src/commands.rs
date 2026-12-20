use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Manager, State};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::address_book::{self, AddressBookEntry, AddressEntryDraft};
use crate::config::{Config, APP_VERSION};
use crate::engine::capture;
use crate::engine::client;
use crate::engine::discovery;
use crate::engine::host;
use crate::engine::protocol::CaptureSettings;
use crate::engine::relay::{self, RelayConfig};
use crate::secrets::{self, DeviceLogin, SavedDevice, SavedLogin};
use crate::service_client::{self, ServiceClient};
use crate::state::{
    emit_viewer_closed, update_host_status, AppState, HostRuntime, HostStatus, ViewerRuntime,
};
use crate::util;
use rdesk_core::ipc::UiConfig;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInfo {
    pub local_ip: String,
    pub hostname: String,
    pub version: String,
    pub service_mode: bool,
    /// `"windows"`, `"linux"`, `"macos"`, `"android"`, or `"ios"`. The viewer
    /// runs everywhere, but capture, input, the service, and the update prompt
    /// are desktop-only, so the UI keys those off this.
    pub platform: String,
}

/// Compile-time target name, reported to the UI by `get_local_info`.
pub const PLATFORM: &str = if cfg!(target_os = "windows") {
    "windows"
} else if cfg!(target_os = "android") {
    "android"
} else if cfg!(target_os = "ios") {
    "ios"
} else if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

/// Snapshot the tray menu renders from. Sent by the UI whenever the host
/// status or config changes; a no-op on mobile, which has no tray.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayStatusUpdate {
    pub running: bool,
    pub relay: bool,
    pub relay_configured: bool,
    pub connected: bool,
    pub peer: Option<String>,
    pub service_mode: bool,
}

#[tauri::command]
pub fn set_window_title(app: AppHandle, title: String) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(window) = app.get_webview_window("main") {
        window
            .set_title(&title)
            .map_err(|err| format!("could not set the window title: {err}"))?;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = (app, title);
    Ok(())
}

#[tauri::command]
pub async fn set_tray_status(app: AppHandle, update: TrayStatusUpdate) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    crate::tray::update(&app, &update);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = (app, update);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveConfigResult {
    pub config: Config,
    pub restart_required: bool,
}

fn non_empty_password(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

fn ui_config(config: &Config) -> UiConfig {
    UiConfig {
        id: config.id.clone(),
        password: config.password.clone(),
        master_password: config.master_password.clone(),
        host_port: config.host_port,
        discovery_port: config.discovery_port,
        monitor_index: config.monitor_index,
        allow_input: config.allow_input,
        allow_multiple_viewers: config.allow_multiple_viewers,
        relay_url: config.relay_url.clone(),
        relay_secret: config.relay_secret.clone(),
        auto_update: config.auto_update,
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectInfo {
    pub viewer_id: u64,
    pub ws_url: String,
    pub host_id: String,
    pub auth_mode: String,
    pub hostname: String,
    pub host_version: String,
    pub width: u32,
    pub height: u32,
    pub monitor: String,
    pub session_id: String,
    pub peer_addr: String,
    pub input_enabled: bool,
    pub preset: String,
    /// Opaque host credential for resuming this session without re-approval.
    pub resume_token: String,
    /// Sessionless tool connection kind: "cli" or "files", null for desktop.
    pub tool: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionIndicatorState {
    pub visible: bool,
    pub peer: Option<String>,
    pub allow_input: bool,
}

#[tauri::command]
pub fn set_connection_indicator(
    app: AppHandle,
    visible: bool,
    peer: Option<String>,
    allow_input: bool,
) -> Result<(), String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        return crate::indicator::set(&app, visible, peer, allow_input);
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, visible, peer, allow_input);
    }
    Ok(())
}

#[tauri::command]
pub fn get_connection_indicator() -> Result<ConnectionIndicatorState, String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        return Ok(crate::indicator::state());
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        Ok(ConnectionIndicatorState::default())
    }
}

#[tauri::command]
pub async fn get_config(
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
) -> Result<Config, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    Ok(merged_config(&state, &service))
}

fn merged_config(state: &AppState, service: &Arc<ServiceClient>) -> Config {
    let mut config = state.config();
    if let Some(host) = service.config() {
        config.id = host.id;
        config.password = host.password;
        config.master_password = host.master_password;
        config.host_port = host.host_port;
        config.discovery_port = host.discovery_port;
        config.monitor_index = host.monitor_index;
        config.allow_input = host.allow_input;
        config.allow_multiple_viewers = host.allow_multiple_viewers;
        config.relay_url = host.relay_url;
        config.relay_secret = host.relay_secret;
        config.auto_update = host.auto_update;
        config.auto_start = true;
    }
    config
}

fn relay_config(config: &Config) -> Result<Option<RelayConfig>, String> {
    if config.relay_url.trim().is_empty() {
        return Ok(None);
    }
    RelayConfig::from_settings(&config.relay_url, &config.relay_secret)
        .map(Some)
        .ok_or_else(|| {
            "The relay server address is not valid. Open Settings and check it.".to_string()
        })
}

#[tauri::command]
pub async fn get_local_info(service: State<'_, Arc<ServiceClient>>) -> Result<LocalInfo, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    Ok(LocalInfo {
        local_ip: util::local_ip(),
        hostname: util::hostname(),
        version: APP_VERSION.to_string(),
        service_mode: service.connected(),
        platform: PLATFORM.to_string(),
    })
}

#[tauri::command]
pub async fn test_relay(
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    url: String,
    secret: String,
    register: bool,
) -> Result<relay::RelayCheck, String> {
    if url.trim().is_empty() {
        return Err("Enter a relay server address first.".to_string());
    }
    let cfg = RelayConfig::from_settings(&url, &secret)
        .ok_or_else(|| "The relay server address is not valid.".to_string())?;
    service.wait_ready(Duration::from_millis(8000)).await;
    let config = merged_config(&state, &service);
    let check = relay::check(&cfg, &config.id).await?;
    if check.online || !register {
        return Ok(check);
    }
    // The saved host is not registered on this relay (usually because the
    // address or secret is new). Prove the settings by registering briefly
    // with the real device ID, then disconnect without touching the saved
    // configuration.
    relay::test_registration(&cfg, &config.id, config.host_port).await
}

#[tauri::command]
pub async fn list_relay_devices(
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
) -> Result<Vec<relay::RelayDevice>, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    let config = merged_config(&state, &service);
    let cfg = relay_config(&config)?.ok_or_else(|| {
        "No relay server is configured. Add one in Settings → Network.".to_string()
    })?;
    relay::list_devices(&cfg).await
}

#[tauri::command]
pub fn list_monitors() -> Result<Vec<capture::Monitor>, String> {
    // Host UI selects a default physical display. Viewers choose any display,
    // including all displays, from the viewer Controls menu.
    capture::list_monitors_fresh()
}

#[tauri::command]
pub async fn save_config(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    config: Config,
) -> Result<SaveConfigResult, String> {
    if service.connected() {
        // Host settings live in ProgramData and are managed by the service.
        // The viewer preset stays in the per-user config.
        if config.password.len() < 6 || config.password.len() > 64 {
            return Err("Password must be between 6 and 64 characters.".to_string());
        }
        let mut current = state.config();
        // UI-only preferences the service does not store ride along here.
        current.minimize_to_tray = config.minimize_to_tray;
        current.master_password_set = config.master_password_set;
        current.viewer_preset = if matches!(
            config.viewer_preset.as_str(),
            "speed" | "balanced" | "quality"
        ) {
            config.viewer_preset.clone()
        } else {
            current.viewer_preset
        };
        state.save_config(&app, &current)?;
        // The hidden master password is only changed through its dedicated
        // command; a normal settings save must never overwrite or clear it.
        let storage_master = service
            .config()
            .map(|host| host.master_password)
            .unwrap_or_else(|| current.master_password.clone());
        let mut service_input = config;
        service_input.master_password = storage_master;
        let (_, restart_required) = service.set_config(ui_config(&service_input)).await?;
        return Ok(SaveConfigResult {
            config: merged_config(&state, &service),
            restart_required,
        });
    }

    let mut next = config.validate_for_save()?;
    let current = state.config();
    // Preserve the hidden master password across ordinary settings saves.
    next.master_password = current.master_password.clone();
    let host_running = state
        .host
        .lock()
        .expect("host lock poisoned")
        .is_some();

    if host_running
        && (next.host_port != current.host_port
            || next.discovery_port != current.discovery_port
            || next.monitor_index != current.monitor_index
            || next.relay_url != current.relay_url
            || next.relay_secret != current.relay_secret)
    {
        return Err(
            "Stop remote control before changing the port, display, or relay settings."
                .to_string(),
        );
    }

    state.save_config(&app, &next)?;

    if let Some(host) = state.host.lock().expect("host lock poisoned").as_ref() {
        host.input_enabled
            .store(next.allow_input, Ordering::Relaxed);
        host.allow_multiple
            .store(next.allow_multiple_viewers, Ordering::Relaxed);
        *host
            .password
            .lock()
            .expect("host password lock poisoned") = next.password.clone();
        *host
            .master_password
            .lock()
            .expect("host master password lock poisoned") =
            non_empty_password(&next.master_password);
    }
    update_host_status(&app, |status| {
        status.port = next.host_port;
        status.allow_input = next.allow_input;
    });
    Ok(SaveConfigResult {
        config: next,
        restart_required: false,
    })
}

#[tauri::command]
pub async fn restart_service(service: State<'_, Arc<ServiceClient>>) -> Result<(), String> {
    service.restart().await
}

/// Ask the Windows service to download and apply the newest release as
/// SYSTEM (no elevation prompt). The service acknowledges once the update
/// download/apply cycle has been triggered.
#[tauri::command]
pub async fn install_update_now(service: State<'_, Arc<ServiceClient>>) -> Result<(), String> {
    service.install_update_now().await
}

#[tauri::command]
pub async fn start_host(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    monitor_index: usize,
) -> Result<HostStatus, String> {
    if service.connected() {
        service.wait_ready(Duration::from_millis(8000)).await;
        if let Some(status) = service.status() {
            return Ok(service_client::service_host_status(&status));
        }
        let config = merged_config(&state, &service);
        return Ok(HostStatus {
            running: true,
            port: config.host_port,
            connected: false,
            peer: None,
            fps: 0.0,
            kbps: 0.0,
            width: 0,
            height: 0,
            monitor: format!("Display {}", config.monitor_index + 1),
            allow_input: config.allow_input,
            relay: !config.relay_url.is_empty(),
        });
    }

    if state.host.lock().expect("host lock poisoned").is_some() {
        return Ok(state
            .host_status
            .lock()
            .expect("host status lock poisoned")
            .clone());
    }

    // Hosting needs a capture backend and input injection, which only exist on
    // Windows and Linux. Say so directly instead of failing further down on a
    // missing display.
    if !cfg!(any(windows, target_os = "linux")) {
        return Err(
            "Hosting is not available on this platform. This build can connect to a \
             Windows or Linux host but cannot share its own screen."
                .to_string(),
        );
    }

    let mut config = state.config();
    config.monitor_index = monitor_index;
    config.allow_input = true;
    let config = config.validate()?;
    let relay_cfg = relay_config(&config)?;
    let monitors = capture::list_monitors()?;
    let monitor = capture::choose_monitor(&monitors, config.monitor_index)
        .ok_or_else(|| "No display is available for screen sharing".to_string())?;

    let listener = TcpListener::bind(("0.0.0.0", config.host_port))
        .await
        .map_err(|e| {
            format!(
                "Could not listen on port {}: {e}. Choose another port in Settings.",
                config.host_port
            )
        })?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Could not read the listening address: {e}"))?
        .port();

    let input_enabled = Arc::new(AtomicBool::new(config.allow_input));
    let allow_multiple = Arc::new(AtomicBool::new(config.allow_multiple_viewers));
    let password = Arc::new(Mutex::new(config.password.clone()));
    let master_password = Arc::new(Mutex::new(non_empty_password(&config.master_password)));
    let cancel = CancellationToken::new();
    let runtime_id = state.next_runtime_id();
    {
        let mut host_slot = state.host.lock().expect("host lock poisoned");
        if host_slot.is_some() {
            return Ok(state
                .host_status
                .lock()
                .expect("host status lock poisoned")
                .clone());
        }
        *host_slot = Some(HostRuntime {
            id: runtime_id,
            cancel: cancel.clone(),
            input_enabled: input_enabled.clone(),
            allow_multiple: allow_multiple.clone(),
            password: password.clone(),
            master_password: master_password.clone(),
        });
    }

    let mut saved = config.clone();
    saved.auto_start = true;
    if let Err(err) = state.save_config(&app, &saved) {
        state.host.lock().expect("host lock poisoned").take();
        return Err(err);
    }

    let host_cfg = host::HostConfig {
        id: config.id.clone(),
        password,
        master_password,
        hostname: util::hostname(),
        port,
        discovery_port: config.discovery_port,
        monitor: monitor.clone(),
        allow_input: input_enabled,
        allow_multiple,
        relay: relay_cfg,
    };

    update_host_status(&app, |status| {
        status.running = true;
        status.port = port;
        status.connected = false;
        status.peer = None;
        status.fps = 0.0;
        status.kbps = 0.0;
        status.width = monitor.width;
        status.height = monitor.height;
        status.monitor = host::monitor_label(&monitor);
        status.allow_input = config.allow_input;
        status.relay = false;
    });

    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        host::run(app_handle.clone(), host_cfg, listener, cancel).await;
        let state = app_handle.state::<AppState>();
        let mut slot = state.host.lock().expect("host lock poisoned");
        if slot.as_ref().is_some_and(|host| host.id == runtime_id) {
            *slot = None;
        }
    });

    Ok(state
        .host_status
        .lock()
        .expect("host status lock poisoned")
        .clone())
}

#[tauri::command]
pub async fn stop_host(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
) -> Result<(), String> {
    if service.connected() {
        return Err("The host is managed by the rDesk Windows service.".to_string());
    }
    let runtime = state.host.lock().expect("host lock poisoned").take();
    if let Some(runtime) = runtime {
        runtime.cancel.cancel();
        if let Some(pending) = state
            .pending_request
            .lock()
            .expect("pending request lock poisoned")
            .take()
        {
            let _ = pending.sender.send(false);
        }
        // Give the listener and the WGC session a moment to release the port.
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    }
    let mut config = state.config();
    config.auto_start = false;
    state.save_config(&app, &config)?;
    update_host_status(&app, |status| {
        status.running = false;
        status.connected = false;
        status.peer = None;
        status.fps = 0.0;
        status.kbps = 0.0;
        status.relay = false;
    });
    Ok(())
}

#[tauri::command]
pub async fn get_host_status(
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
) -> Result<HostStatus, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    if let Some(status) = service.status() {
        return Ok(service_client::service_host_status(&status));
    }
    Ok(state
        .host_status
        .lock()
        .expect("host status lock poisoned")
        .clone())
}

#[tauri::command]
pub async fn set_password(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    password: String,
) -> Result<Config, String> {
    if service.connected() {
        if password.len() < 6 || password.len() > 64 {
            return Err("Password must be between 6 and 64 characters.".to_string());
        }
        service.set_password(password).await?;
        return Ok(merged_config(&state, &service));
    }
    if password.len() < 6 || password.len() > 64 {
        return Err("Password must be between 6 and 64 characters.".to_string());
    }
    let mut config = state.config();
    config.password = password.clone();
    state.save_config(&app, &config)?;
    if let Some(host) = state.host.lock().expect("host lock poisoned").as_ref() {
        *host
            .password
            .lock()
            .expect("host password lock poisoned") = password;
    }
    Ok(config)
}

#[tauri::command]
pub async fn set_master_password(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    password: String,
) -> Result<Config, String> {
    if password.len() < 12 || password.len() > 64 {
        return Err("Master password must be between 12 and 64 characters.".to_string());
    }
    if service.connected() {
        service.set_master_password(password).await?;
        return Ok(merged_config(&state, &service));
    }
    let mut config = state.config();
    config.master_password = password.clone();
    config.master_password_set = true;
    state.save_config(&app, &config)?;
    if let Some(host) = state.host.lock().expect("host lock poisoned").as_ref() {
        *host
            .master_password
            .lock()
            .expect("host master password lock poisoned") = non_empty_password(&password);
    }
    Ok(config)
}

#[tauri::command]
pub async fn regenerate_password(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
) -> Result<Config, String> {
    if service.connected() {
        let password = util::generate_password();
        service.set_password(password).await?;
        return Ok(merged_config(&state, &service));
    }
    let mut config = state.config();
    config.password = util::generate_password();
    state.save_config(&app, &config)?;
    if let Some(host) = state.host.lock().expect("host lock poisoned").as_ref() {
        *host
            .password
            .lock()
            .expect("host password lock poisoned") = config.password.clone();
    }
    Ok(config)
}

#[tauri::command]
pub async fn regenerate_id(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
) -> Result<Config, String> {
    if service.connected() {
        return Err("The device ID is managed by the rDesk Windows service.".to_string());
    }
    if state.host.lock().expect("host lock poisoned").is_some() {
        return Err("Stop remote control before generating a new ID.".to_string());
    }
    let mut config = state.config();
    config.id = util::generate_id();
    state.save_config(&app, &config)?;
    Ok(config)
}

#[tauri::command]
pub async fn discover_peers(
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    timeout_ms: u64,
) -> Result<Vec<discovery::Peer>, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    let config = merged_config(&state, &service);
    discovery::discover(timeout_ms, config.discovery_port, Some(&config.id)).await
}

#[tauri::command]
pub async fn contact_peer(
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    target: String,
) -> Result<client::ContactInfo, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    let config = merged_config(&state, &service);
    let relay_cfg = relay_config(&config)?;
    let mut info = client::contact(
        &target,
        config.discovery_port,
        &config.id,
        relay_cfg.as_ref(),
    )
    .await?;
    if !info.address.starts_with("relay:") {
        info.mac = rdesk_core::wol::lookup_mac(&info.address);
    }
    Ok(info)
}

#[tauri::command]
pub async fn wake_on_lan(mac: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || rdesk_core::wol::send_magic_packet(&mac))
        .await
        .map_err(|err| err.to_string())?
}

#[tauri::command]
pub async fn lookup_mac(target: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || rdesk_core::wol::lookup_mac(&target))
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn connect_peer(
    app: AppHandle,
    state: State<'_, AppState>,
    target: String,
    address: String,
    mode: String,
    password: String,
    preset: String,
    resume_token: Option<String>,
) -> Result<ConnectInfo, String> {
    // One approval handshake owns the pending-password channel, so serialise
    // connection attempts. Tabs that are already connected keep running.
    if state.viewer_connecting.swap(true, Ordering::SeqCst) {
        return Err("Another connection is still being set up.".to_string());
    }
    let _reset = ConnectingGuard(&state.viewer_connecting);
    connect_peer_inner(
        app,
        &state,
        target,
        address,
        mode,
        password,
        preset,
        resume_token,
        None,
    )
    .await
}

#[tauri::command]
pub async fn connect_tool_peer(
    app: AppHandle,
    state: State<'_, AppState>,
    target: String,
    address: String,
    mode: String,
    password: String,
    preset: String,
    resume_token: Option<String>,
    tool: String,
) -> Result<ConnectInfo, String> {
    if !matches!(tool.as_str(), "cli" | "files") {
        return Err("Unknown sessionless tool connection.".to_string());
    }
    if state.viewer_connecting.swap(true, Ordering::SeqCst) {
        return Err("Another connection is still being set up.".to_string());
    }
    let _reset = ConnectingGuard(&state.viewer_connecting);
    connect_peer_inner(
        app,
        &state,
        target,
        address,
        mode,
        password,
        preset,
        resume_token,
        Some(tool),
    )
    .await
}

/// Clears the single-flight connection flag on every exit path, including
/// cancelled futures and panics.
struct ConnectingGuard<'a>(&'a AtomicBool);

impl Drop for ConnectingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

async fn connect_peer_inner(
    app: AppHandle,
    state: &AppState,
    target: String,
    address: String,
    mode: String,
    password: String,
    preset: String,
    resume_token: Option<String>,
    tool: Option<String>,
) -> Result<ConnectInfo, String> {
    let auth_mode = mode.parse::<client::AuthMode>()?;
    let service = app.state::<Arc<ServiceClient>>();
    service.wait_ready(Duration::from_millis(8000)).await;
    let mut config = merged_config(&state, &service);
    let relay_cfg = relay_config(&config)?;
    let settings = CaptureSettings::preset(&preset);
    let connect_target = if address.trim().is_empty() {
        target.as_str()
    } else {
        address.as_str()
    };
    crate::state::log_event(
        &app,
        format!(
            "viewer connecting: target={target} address={address} mode={mode} tool={:?} relay={:?}",
            tool,
            relay_cfg.as_ref().map(|relay| relay.url.as_str())
        ),
    );
    let prepared = match client::connect(
        connect_target,
        &password,
        auth_mode,
        resume_token.as_deref(),
        config.discovery_port,
        &config.id,
        &app,
        &util::hostname(),
        relay_cfg.as_ref(),
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(err) => {
            crate::state::log_event(&app, format!("viewer connect failed: {err}"));
            return Err(err);
        }
    };
    if tool.is_some() && !prepared.hello.tools {
        return Err(
            "This host does not support sessionless CLI/file connections. Update rDesk on the remote machine."
                .to_string(),
        );
    }
    crate::state::log_event(
        &app,
        format!(
            "viewer connected: peer={} host={} tool={:?}",
            prepared.addr, prepared.hello.hostname, tool
        ),
    );

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("Could not open the local viewer stream: {e}"))?;
    let ws_port = listener
        .local_addr()
        .map_err(|e| format!("Could not read the local viewer address: {e}"))?
        .port();
    let token = util::random_hex(24);
    let ws_url = format!("ws://127.0.0.1:{ws_port}/?token={token}");
    let cancel = CancellationToken::new();
    let viewer_id = state.next_runtime_id();

    {
        let mut viewers = state.viewers.lock().expect("viewer lock poisoned");
        viewers.insert(
            viewer_id,
            ViewerRuntime {
                cancel: cancel.clone(),
            },
        );
    }

    config.viewer_preset = if matches!(preset.as_str(), "speed" | "balanced" | "quality") {
        preset.clone()
    } else {
        "balanced".to_string()
    };
    let _ = state.save_config(&app, &config);

    let hello = prepared.hello.clone();
    let peer_addr = prepared.addr.to_string();
    let result = ConnectInfo {
        viewer_id,
        ws_url,
        host_id: hello.host_id,
        auth_mode: auth_mode.as_str().to_string(),
        hostname: hello.hostname,
        host_version: hello.host_version,
        width: hello.width,
        height: hello.height,
        monitor: hello.monitor,
        session_id: hello.session_id,
        peer_addr,
        input_enabled: hello.input_enabled,
        preset: config.viewer_preset,
        resume_token: hello.resume_token,
        tool: tool.clone(),
    };

    let app_handle = app.clone();
    let local_hostname = util::hostname();
    let connected_hostname = result.hostname.clone();
    tauri::async_runtime::spawn(async move {
        let tools_only = tool.is_some();
        let outcome = client::run(
            prepared,
            listener,
            token,
            settings,
            local_hostname,
            cancel.clone(),
            tools_only,
        )
        .await;
        {
            let state = app_handle.state::<AppState>();
            let mut viewers = state.viewers.lock().expect("viewer lock poisoned");
            viewers.remove(&viewer_id);
        }
        let reason = match outcome {
            Ok(()) => {
                if cancel.is_cancelled() {
                    "Disconnected".to_string()
                } else {
                    format!("Session with {connected_hostname} ended")
                }
            }
            Err(err) => err,
        };
        emit_viewer_closed(&app_handle, viewer_id, reason);
    });

    Ok(result)
}

#[tauri::command]
pub async fn request_remote_update(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    target: String,
    password: String,
) -> Result<String, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    let config = merged_config(&state, &service);
    let relay_cfg = relay_config(&config)?;
    crate::state::log_event(&app, format!("remote update request: target={target}"));
    match client::remote_update(
        &target,
        &password,
        config.discovery_port,
        &config.id,
        &app,
        &util::hostname(),
        relay_cfg.as_ref(),
    )
    .await
    {
        Ok(message) => {
            crate::state::log_event(&app, format!("remote update accepted: {message}"));
            Ok(message)
        }
        Err(err) => {
            crate::state::log_event(&app, format!("remote update failed: {err}"));
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn request_remote_restart(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    target: String,
    password: String,
) -> Result<String, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    let config = merged_config(&state, &service);
    let relay_cfg = relay_config(&config)?;
    crate::state::log_event(&app, format!("remote restart request: target={target}"));
    match client::remote_restart(
        &target,
        &password,
        config.discovery_port,
        &config.id,
        &app,
        &util::hostname(),
        relay_cfg.as_ref(),
    )
    .await
    {
        Ok(message) => {
            crate::state::log_event(&app, format!("remote restart accepted: {message}"));
            Ok(message)
        }
        Err(err) => {
            crate::state::log_event(&app, format!("remote restart failed: {err}"));
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn request_remote_windows_update(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    target: String,
    password: String,
) -> Result<String, String> {
    service.wait_ready(Duration::from_millis(8000)).await;
    let config = merged_config(&state, &service);
    let relay_cfg = relay_config(&config)?;
    crate::state::log_event(&app, format!("remote Windows Update request: target={target}"));
    match client::remote_windows_update(
        &target,
        &password,
        config.discovery_port,
        &config.id,
        &app,
        &util::hostname(),
        relay_cfg.as_ref(),
    )
    .await
    {
        Ok(message) => {
            crate::state::log_event(&app, format!("remote Windows Update accepted: {message}"));
            Ok(message)
        }
        Err(err) => {
            crate::state::log_event(&app, format!("remote Windows Update failed: {err}"));
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn send_password_proof(app: AppHandle, password: String) -> Result<(), String> {
    if password.is_empty() {
        return Err("Enter a password first.".to_string());
    }
    client::submit_password(&app, &password).await
}

#[tauri::command]
pub fn disconnect_peer(state: State<'_, AppState>, viewer_id: u64) -> Result<(), String> {
    if let Some(viewer) = state
        .viewers
        .lock()
        .expect("viewer lock poisoned")
        .remove(&viewer_id)
    {
        viewer.cancel.cancel();
    }
    Ok(())
}

#[tauri::command]
pub fn respond_connection_request(
    state: State<'_, AppState>,
    service: State<'_, Arc<ServiceClient>>,
    request_id: String,
    accept: bool,
) -> Result<(), String> {
    if service.connected() {
        service.respond_approval(&request_id, accept);
        return Ok(());
    }
    let pending = {
        let mut slot = state
            .pending_request
            .lock()
            .expect("pending request lock poisoned");
        if slot.as_ref().is_some_and(|request| request.id == request_id) {
            slot.take()
        } else {
            None
        }
    };
    let Some(pending) = pending else {
        return Err("That connection request is no longer active.".to_string());
    };
    pending
        .sender
        .send(accept)
        .map_err(|_| "The requesting viewer disconnected.".to_string())
}

#[tauri::command]
pub fn list_saved_devices(app: AppHandle) -> Result<Vec<SavedDevice>, String> {
    secrets::list(&app)
}

#[tauri::command]
pub fn save_device_password(
    app: AppHandle,
    host_id: String,
    label: String,
    target: String,
    password: String,
) -> Result<Vec<SavedDevice>, String> {
    secrets::save(&app, &host_id, &label, &target, &password)
}

#[tauri::command]
pub fn get_saved_password(app: AppHandle, host_id: String) -> Result<Option<String>, String> {
    secrets::get_password(&app, &host_id)
}

#[tauri::command]
pub fn forget_device_password(
    app: AppHandle,
    host_id: String,
) -> Result<Vec<SavedDevice>, String> {
    secrets::forget(&app, &host_id)
}

#[tauri::command]
pub fn list_device_logins(app: AppHandle) -> Result<Vec<SavedLogin>, String> {
    secrets::list_logins(&app)
}

#[tauri::command]
pub fn get_device_login(app: AppHandle, host_id: String) -> Result<Option<DeviceLogin>, String> {
    secrets::get_login(&app, &host_id)
}

#[tauri::command]
pub fn save_device_login(
    app: AppHandle,
    host_id: String,
    username: String,
    password: String,
) -> Result<(), String> {
    secrets::save_login(&app, &host_id, &username, &password)
}

#[tauri::command]
pub fn forget_device_login(app: AppHandle, host_id: String) -> Result<(), String> {
    secrets::forget_login(&app, &host_id)
}

#[tauri::command]
pub fn list_address_book(app: AppHandle) -> Result<Vec<AddressBookEntry>, String> {
    let saved = secrets::list(&app)?;
    address_book::list_or_seed(&app, &saved)
}

#[tauri::command]
pub fn save_address_entry(
    app: AppHandle,
    entry: AddressEntryDraft,
) -> Result<Vec<AddressBookEntry>, String> {
    address_book::save(&app, entry)
}

#[tauri::command]
pub fn delete_address_entry(app: AppHandle, id: String) -> Result<Vec<AddressBookEntry>, String> {
    address_book::remove(&app, &id)
}

#[tauri::command]
pub fn touch_address_entry(
    app: AppHandle,
    target: String,
    label: String,
    host_id: String,
) -> Result<Vec<AddressBookEntry>, String> {
    address_book::touch(&app, &target, &label, &host_id)
}

/// Reads the local system clipboard as plain text.
#[tauri::command]
pub fn read_clipboard() -> Result<Option<String>, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        // rdesk_core::clipboard is the mobile source of truth; the platform
        // has no clipboard backend, so this is simply empty.
        return Ok(rdesk_core::clipboard::get());
    }
    #[cfg(target_os = "linux")]
    {
        // Keep one clipboard handle alive: under Wayland the object owns the
        // selection and must stay around to serve paste requests.
        return with_linux_clipboard(|clipboard| match clipboard.get_text() {
            Ok(text) => Ok(Some(text)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(err) => Err(err.to_string()),
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "ios")))]
    {
        let mut clipboard = arboard::Clipboard::new().map_err(|err| err.to_string())?;
        match clipboard.get_text() {
            Ok(text) => Ok(Some(text)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }
}

/// Replaces the local system clipboard with plain text.
#[tauri::command]
pub fn write_clipboard(text: String) -> Result<(), String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        return rdesk_core::clipboard::set(&text);
    }
    #[cfg(target_os = "linux")]
    {
        return with_linux_clipboard(|clipboard| {
            clipboard.set_text(text).map_err(|err| err.to_string())
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "ios")))]
    {
        let mut clipboard = arboard::Clipboard::new().map_err(|err| err.to_string())?;
        clipboard.set_text(text).map_err(|err| err.to_string())
    }
}

#[cfg(target_os = "linux")]
static LINUX_CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

/// Runs one clipboard operation on a long-lived handle. Wayland and X11 make
/// the setting process responsible for serving the data, so dropping the
/// handle immediately after `set_text` can make the copied text disappear.
#[cfg(target_os = "linux")]
fn with_linux_clipboard<R>(
    action: impl FnOnce(&mut arboard::Clipboard) -> Result<R, String>,
) -> Result<R, String> {
    let mut guard = LINUX_CLIPBOARD
        .lock()
        .map_err(|_| "The system clipboard is unavailable".to_string())?;
    if guard.is_none() {
        *guard = Some(arboard::Clipboard::new().map_err(|err| err.to_string())?);
    }
    action(guard.as_mut().expect("clipboard initialized"))
}

/// Native Save As dialog for a downloaded remote file.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
pub fn pick_save_path(suggested: String) -> Option<String> {
    rfd::FileDialog::new()
        .set_file_name(&suggested)
        .save_file()
        .map(|path| path.to_string_lossy().to_string())
}

/// `rfd` has no mobile backend. Returning `None` makes the viewer skip the
/// prompt and fall back to its own default path, which is what the UI already
/// does when the user cancels the desktop dialog.
#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub fn pick_save_path(_suggested: String) -> Option<String> {
    None
}

/// Metadata for a local path dropped onto the viewer for upload.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFileInfo {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

/// One base64-encoded chunk read from a local upload path.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFileChunk {
    pub data: String,
    pub bytes: u64,
}

#[tauri::command]
pub async fn local_file_info(path: String) -> Result<LocalFileInfo, String> {
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|err| format!("Could not inspect {path}: {err}"))?;
    let name = std::path::Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.clone());
    Ok(LocalFileInfo {
        name,
        size: meta.len(),
        is_dir: meta.is_dir(),
    })
}

#[tauri::command]
pub async fn list_local_directory(
    path: String,
) -> Result<Vec<rdesk_core::protocol::FileEntry>, String> {
    let (_, entries, error) = rdesk_core::files::list(&path).await;
    if error.is_empty() {
        Ok(entries)
    } else {
        Err(error)
    }
}

#[tauri::command]
pub async fn read_local_file_chunk(
    path: String,
    offset: u64,
    length: usize,
) -> Result<LocalFileChunk, String> {
    use base64::Engine;
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let length = length.clamp(1, rdesk_core::files::CHUNK_V3);
    let mut file = tokio::fs::File::open(&path)
        .await
        .map_err(|err| format!("Could not open {path}: {err}"))?;
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(|err| format!("Could not seek {path}: {err}"))?;
    let mut buffer = vec![0u8; length];
    let read = file
        .read(&mut buffer)
        .await
        .map_err(|err| format!("Could not read {path}: {err}"))?;
    buffer.truncate(read);
    Ok(LocalFileChunk {
        data: base64::engine::general_purpose::STANDARD.encode(&buffer),
        bytes: read as u64,
    })
}

struct LocalDownload {
    writer: std::io::BufWriter<std::fs::File>,
    path: String,
}

fn local_downloads() -> &'static Mutex<std::collections::HashMap<u64, LocalDownload>> {
    static DOWNLOADS: std::sync::OnceLock<Mutex<std::collections::HashMap<u64, LocalDownload>>> =
        std::sync::OnceLock::new();
    DOWNLOADS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Opens the destination file for a streamed download. Keeping the handle
/// open across chunks avoids reopening the file for every 256 KiB block.
#[tauri::command]
pub async fn begin_file_download(transfer_id: u64, path: String) -> Result<(), String> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
        .map_err(|err| format!("could not create {path}: {err}"))?;
    let mut downloads = local_downloads()
        .lock()
        .map_err(|_| "download writer lock poisoned".to_string())?;
    downloads.insert(
        transfer_id,
        LocalDownload {
            writer: std::io::BufWriter::with_capacity(256 * 1024, file),
            path,
        },
    );
    Ok(())
}

/// Appends one base64-encoded download chunk to the open transfer writer.
#[tauri::command]
pub async fn append_file_download(transfer_id: u64, data: String) -> Result<(), String> {
    append_file_download_chunks(transfer_id, vec![data]).await
}

/// Appends a batch of base64-encoded download chunks with one local write call.
#[tauri::command]
pub async fn append_file_download_chunks(
    transfer_id: u64,
    chunks: Vec<String>,
) -> Result<(), String> {
    use base64::Engine;
    use std::io::Write;

    let mut downloads = local_downloads()
        .lock()
        .map_err(|_| "download writer lock poisoned".to_string())?;
    let download = downloads
        .get_mut(&transfer_id)
        .ok_or_else(|| "download is not open".to_string())?;
    for data in &chunks {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.as_bytes())
            .map_err(|err| format!("invalid download chunk: {err}"))?;
        download
            .writer
            .write_all(&bytes)
            .map_err(|err| format!("could not write {}: {err}", download.path))?;
    }
    Ok(())
}

/// Flushes and closes a completed download.
#[tauri::command]
pub async fn finish_file_download(transfer_id: u64) -> Result<(), String> {
    use std::io::Write;

    let download = local_downloads()
        .lock()
        .map_err(|_| "download writer lock poisoned".to_string())?
        .remove(&transfer_id);
    let Some(mut download) = download else {
        return Ok(());
    };
    if let Err(err) = download.writer.flush() {
        let path = download.path.clone();
        drop(download);
        let _ = std::fs::remove_file(&path);
        return Err(format!("could not finish {path}: {err}"));
    }
    Ok(())
}

/// Drops an unfinished download writer and optionally deletes the partial file.
#[tauri::command]
pub async fn abort_file_download(transfer_id: u64, remove_file: bool) -> Result<(), String> {
    let download = local_downloads()
        .lock()
        .map_err(|_| "download writer lock poisoned".to_string())?
        .remove(&transfer_id);
    if let Some(download) = download {
        let path = download.path.clone();
        drop(download);
        if remove_file {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(())
}

/// Appends one base64-encoded download chunk to a local file.
#[tauri::command]
pub fn write_file_chunk(path: String, data: String, append: bool) -> Result<(), String> {
    use base64::Engine;
    use std::io::Write;

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|err| err.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true);
    if append {
        options.append(true);
    } else {
        options.truncate(true);
    }
    let mut file = options
        .open(&path)
        .map_err(|err| format!("could not open {path}: {err}"))?;
    file.write_all(&bytes)
        .map_err(|err| format!("could not write {path}: {err}"))
}
