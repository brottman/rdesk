mod agent;
mod autoupdate;
mod config;
mod control;
mod firewall;
mod log;
mod pipe;
mod restart;
mod ui;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
    SERVICE_ACCEPT_STOP, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS,
};

use rdesk_core::io::BoxedIo;
use rdesk_core::ipc::{ServiceStatus, UiConfig};
use rdesk_core::relay::{RelayConfig, RelayHostEvents};
use rdesk_core::{discovery, util};

const SERVICE_NAME: &str = "rDeskHost";

static CANCEL: OnceLock<CancellationToken> = OnceLock::new();
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Feeds relay status and errors into the UI hub and the service log.
struct ServiceRelayEvents {
    hub: Arc<ui::UiHub>,
}

impl RelayHostEvents for ServiceRelayEvents {
    fn online(&self, online: bool) {
        self.hub.update(|status| status.relay = online);
        log::write(format!(
            "relay {}",
            if online { "connected" } else { "disconnected" }
        ));
    }

    fn log(&self, message: String) {
        log::write(message);
    }

    fn error(&self, message: String) {
        log::write(message);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // The restart helper is a detached child of the service. It must not enter
    // the service dispatcher; it only waits for the old process to stop and
    // starts the service again.
    if args.iter().any(|arg| arg == "--restart-helper") {
        restart::run_helper();
        return;
    }

    let data_dir = parse_data_dir(&args);

    if args.iter().any(|arg| arg == "--install") {
        match install(&data_dir) {
            Ok(()) => println!("Installed and started {SERVICE_NAME}."),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    } else if args.iter().any(|arg| arg == "--uninstall") {
        match uninstall() {
            Ok(()) => println!("Removed {SERVICE_NAME}."),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
    } else if args.iter().any(|arg| arg == "--service") {
        run_service(data_dir);
    } else if args.iter().any(|arg| arg == "--console") {
        run_console(data_dir, !args.iter().any(|arg| arg == "--no-agent"));
    } else {
        println!(
            "rDesk host service\n\n\
             Usage:\n  \
             rdesk-service --install [--data-dir DIR]\n  \
             rdesk-service --uninstall\n  \
             rdesk-service --console [--no-agent] [--data-dir DIR]\n  \
             rdesk-service --service [--data-dir DIR]   (used by the SCM)\n\n\
             Default data directory: {}",
            default_data_dir().display()
        );
    }
}

// ---------------------------------------------------------------------------
// Service control
// ---------------------------------------------------------------------------

fn run_service(data_dir: PathBuf) {
    let _ = DATA_DIR.set(data_dir);
    let name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_ptr() as *mut u16,
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if ok == 0 {
        eprintln!(
            "StartServiceCtrlDispatcherW failed: {}",
            std::io::Error::last_os_error()
        );
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let name = wide(SERVICE_NAME);
    let handle = RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(service_handler), null());
    report(handle, SERVICE_START_PENDING, 0, 5000);

    let data_dir = DATA_DIR
        .get()
        .cloned()
        .unwrap_or_else(default_data_dir);
    log::init(&data_dir);
    log::write("service starting");

    let cancel = CancellationToken::new();
    let _ = CANCEL.set(cancel.clone());

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            log::write(format!("could not create the runtime: {err}"));
            report(handle, SERVICE_STOPPED, 0, 0);
            return;
        }
    };

    report(handle, SERVICE_RUNNING, SERVICE_ACCEPT_STOP, 0);
    runtime.block_on(run(data_dir, cancel, true));
    report(handle, SERVICE_STOPPED, 0, 0);
}

unsafe extern "system" fn service_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    if control == SERVICE_CONTROL_STOP {
        if let Some(cancel) = CANCEL.get() {
            cancel.cancel();
        }
    }
    0
}

unsafe fn report(handle: SERVICE_STATUS_HANDLE, state: u32, accepted: u32, wait_hint: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint,
    };
    SetServiceStatus(handle, &status);
}

// ---------------------------------------------------------------------------
// Console mode
// ---------------------------------------------------------------------------

fn run_console(data_dir: PathBuf, launch_agents: bool) {
    log::init(&data_dir);
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("could not create the runtime: {err}");
            std::process::exit(1);
        }
    };

    runtime.block_on(async move {
        let cancel = CancellationToken::new();
        let signal = cancel.clone();
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            signal.cancel();
        });
        run(data_dir, cancel, launch_agents).await;
    });
}

// ---------------------------------------------------------------------------
// Host loop
// ---------------------------------------------------------------------------

async fn run(data_dir: PathBuf, cancel: CancellationToken, launch_agents: bool) {
    let config = match config::load_or_create(&data_dir) {
        Ok(config) => Arc::new(config),
        Err(err) => {
            log::write(format!("could not load the host config: {err}"));
            return;
        }
    };

    log::write(format!(
        "host id={} port={} discovery={} monitor={} allow_input={} relay={}",
        config.id,
        config.host_port,
        config.discovery_port,
        config.monitor_index,
        config.allow_input,
        if config.relay_url.is_empty() {
            "disabled"
        } else {
            "configured"
        }
    ));

    // The installer only knows the default ports; follow the imported or
    // customized config so direct connections reach the real listener.
    firewall::ensure(config.host_port, config.discovery_port);
    if !config.auto_start {
        log::write("auto-start is disabled in the config; the service still listens");
    }

    let sddl = pipe::current_user_sddl().unwrap_or_else(|err| {
        log::write(format!("pipe ACL fallback: {err}"));
        "D:(A;;GA;;;SY)(A;;GA;;;BA)".to_string()
    });
    // The UI is opened by the interactive user, not SYSTEM; give that pipe the
    // extra interactive-users entry. The control and agent pipes stay
    // SYSTEM/Administrators only.
    let ui_sddl = pipe::ui_sddl().unwrap_or_else(|err| {
        log::write(format!("ui pipe ACL fallback: {err}"));
        format!("{sddl}(A;;GA;;;IU)")
    });
    let status = ServiceStatus {
        id: config.id.clone(),
        version: rdesk_core::APP_VERSION.to_string(),
        port: config.host_port,
        agent_connected: false,
        session_active: false,
        indicator_active: false,
        peer: None,
        monitor: config.monitor_index,
        allow_input: config.allow_input,
        relay: false,
        fps: 0.0,
        kbps: 0.0,
        width: 0,
        height: 0,
    };
    let ui_config = UiConfig {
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
    };
    let (relay_tx, relay_rx) = mpsc::unbounded_channel::<Option<RelayConfig>>();
    let (update_tx, update_rx) = mpsc::unbounded_channel::<ui::UpdateWake>();
    let hub = ui::UiHub::new(
        status,
        ui_config,
        data_dir.clone(),
        relay_tx.clone(),
        update_tx.clone(),
    );
    tokio::spawn(ui::serve(
        pipe::UI_PIPE,
        ui_sddl,
        hub.clone(),
        cancel.clone(),
    ));
    tokio::spawn(control::serve(
        pipe::CONTROL_PIPE,
        sddl.clone(),
        hub.clone(),
        cancel.clone(),
    ));
    let (viewer_tx, viewer_rx) = mpsc::channel::<(BoxedIo, String)>(16);
    // Relay loop manager: owns the registration loop and restarts it whenever
    // Settings saves new relay settings, so configuring (or clearing) the
    // relay on an already-running service takes effect immediately instead of
    // at the next restart. The initial settings are sent through the same
    // channel so startup goes through exactly one code path.
    {
        let _ = relay_tx.send(RelayConfig::from_settings(
            &config.relay_url,
            &config.relay_secret,
        ));
        let relay_id = config.id.clone();
        let relay_name = util::hostname();
        let relay_port = config.host_port;
        let manager_hub = hub.clone();
        // Clone the handles the later direct-listener and agent-supervisor
        // code still needs; the manager owns these copies.
        let cancel = cancel.clone();
        let viewer_tx = viewer_tx.clone();
        tokio::spawn(async move {
            let mut relay_rx = relay_rx;
            let mut task: Option<tokio::task::JoinHandle<()>> = None;
            let mut active: Option<RelayConfig> = None;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    change = relay_rx.recv() => {
                        let Some(next) = change else { break };
                        if next == active {
                            continue;
                        }
                        if let Some(old) = task.take() {
                            old.abort();
                            let _ = old.await;
                        }
                        active = next.clone();
                        manager_hub.update(|status| status.relay = false);
                        if let Some(relay_cfg) = next {
                            let session_tx = viewer_tx.clone();
                            let events: Arc<dyn RelayHostEvents> =
                                Arc::new(ServiceRelayEvents { hub: manager_hub.clone() });
                            let child_cancel = cancel.child_token();
                            let loop_id = relay_id.clone();
                            let loop_name = relay_name.clone();
                            task = Some(tokio::spawn(async move {
                                rdesk_core::relay::host_loop(
                                    relay_cfg,
                                    loop_id,
                                    loop_name,
                                    rdesk_core::APP_VERSION.to_string(),
                                    relay_port,
                                    session_tx,
                                    child_cancel,
                                    events,
                                )
                                .await;
                            }));
                        }
                    }
                }
            }
            if let Some(task) = task {
                task.abort();
            }
        });
    }
    // Updates: manual only. The loop below waits for an explicit request
    // from the UI, tray, or an authenticated viewer.
    tokio::spawn(autoupdate::run(
        cancel.clone(),
        hub.clone(),
        data_dir.clone(),
        update_rx,
    ));
    if launch_agents {
        tokio::spawn(agent::supervise(
            data_dir.clone(),
            viewer_rx,
            sddl,
            cancel.clone(),
            hub,
        ));
    } else {
        log::write("agent supervisor disabled (--no-agent)");
        drop(viewer_rx);
    }

    let discovery_cancel = cancel.child_token();
    let discovery_cfg = discovery::AnnouncementConfig {
        id: config.id.clone(),
        hostname: util::hostname(),
        port: config.host_port,
        discovery_port: config.discovery_port,
    };
    tokio::spawn(async move {
        if let Err(err) = discovery::announce_loop(discovery_cfg, discovery_cancel).await {
            log::write(format!("LAN discovery is unavailable: {err}"));
        }
    });

    let listener = match TcpListener::bind(("0.0.0.0", config.host_port)).await {
        Ok(listener) => listener,
        Err(err) => {
            log::write(format!(
                "could not listen on port {}: {err}",
                config.host_port
            ));
            return;
        }
    };
    log::write(format!("listening on 0.0.0.0:{}", config.host_port));

    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, addr)) => {
                        match viewer_tx.try_send((Box::new(stream), addr.to_string())) {
                            Ok(()) => log::write(format!("viewer queued from {addr}")),
                            Err(_) => log::write(format!(
                                "viewer from {addr} rejected: viewer queue is full"
                            )),
                        }
                    }
                    Err(err) => {
                        log::write(format!("accept failed: {err}"));
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        }
    }

    log::write("service stopped");
}

// ---------------------------------------------------------------------------
// Install helpers
// ---------------------------------------------------------------------------

fn install(data_dir: &Path) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("could not resolve the service executable: {err}"))?;

    // Seed ProgramData from the elevated user's AppData before the service
    // starts, then lock the directory down to SYSTEM/Administrators. The
    // password is machine-scope DPAPI, so a Users-readable directory would let
    // any local user decrypt it. Set the directory ACL first so the config file
    // is created with the restricted inheritance.
    std::fs::create_dir_all(data_dir)
        .map_err(|err| format!("could not create {}: {err}", data_dir.display()))?;
    restrict_data_dir(data_dir)?;
    config::load_or_create(data_dir)
        .map_err(|err| format!("could not prepare the host config: {err}"))?;
    restrict_file(&data_dir.join("config.json"))?;

    let bin = format!(
        "\"{}\" --service --data-dir \"{}\"",
        exe.display(),
        data_dir.display()
    );
    sc(&[
        "create",
        SERVICE_NAME,
        "binPath=",
        &bin,
        "start=",
        "auto",
        "DisplayName=",
        "rDesk Host",
    ])?;
    let _ = sc(&[
        "description",
        SERVICE_NAME,
        "rDesk host service (SYSTEM)",
    ]);
    let _ = sc(&[
        "failure",
        SERVICE_NAME,
        "reset=",
        "86400",
        "actions=",
        "restart/5000/restart/10000/restart/30000",
    ]);
    sc(&["start", SERVICE_NAME])
}

/// Restricts `data_dir` to SYSTEM and Administrators. SIDs are used instead of
/// localized account names. The inheritable ACEs apply to files created later;
/// `restrict_file` fixes the config that may already exist.
fn restrict_data_dir(data_dir: &Path) -> Result<(), String> {
    let output = std::process::Command::new("icacls.exe")
        .arg(data_dir)
        .args([
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
        ])
        .output()
        .map_err(|err| format!("could not run icacls.exe: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "icacls.exe failed: {} {}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// Applies an explicit DACL to one file. `/T` with inheritable ACEs on a file
/// can leave it with an empty DACL, so files are granted explicitly.
fn restrict_file(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let output = std::process::Command::new("icacls.exe")
        .arg(path)
        .args([
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:F",
            "*S-1-5-32-544:F",
        ])
        .output()
        .map_err(|err| format!("could not run icacls.exe: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "icacls.exe failed for {}: {} {}",
            path.display(),
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn uninstall() -> Result<(), String> {
    // The agent is a separate SYSTEM process, not a service child that Windows
    // terminates with the service. Kill it before removing the service files.
    let _ = std::process::Command::new("taskkill.exe")
        .args(["/F", "/IM", "rdesk-agent.exe"])
        .output();
    let _ = sc(&["stop", SERVICE_NAME]);
    std::thread::sleep(Duration::from_millis(1200));
    sc(&["delete", SERVICE_NAME])
}

fn sc(args: &[&str]) -> Result<(), String> {
    let output = std::process::Command::new("sc.exe")
        .args(args)
        .output()
        .map_err(|err| format!("could not run sc.exe: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!(
            "sc.exe {:?} failed: {} {}",
            args,
            stdout.trim(),
            stderr.trim()
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn parse_data_dir(args: &[String]) -> PathBuf {
    args.iter()
        .position(|arg| arg == "--data-dir")
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from)
        .unwrap_or_else(default_data_dir)
}

fn default_data_dir() -> PathBuf {
    PathBuf::from(
        std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string()),
    )
    .join("rDesk")
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
