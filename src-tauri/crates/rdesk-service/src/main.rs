mod agent;
mod config;
mod log;
mod pipe;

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

use rdesk_core::{discovery, util};

const SERVICE_NAME: &str = "rDeskHost";

static CANCEL: OnceLock<CancellationToken> = OnceLock::new();
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

fn main() {
    let args: Vec<String> = std::env::args().collect();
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
        run_console(data_dir);
    } else {
        println!(
            "rDesk host service\n\n\
             Usage:\n  \
             rdesk-service --install [--data-dir DIR]\n  \
             rdesk-service --uninstall\n  \
             rdesk-service --console [--data-dir DIR]\n  \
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
    runtime.block_on(run(data_dir, cancel));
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

fn run_console(data_dir: PathBuf) {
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
        run(data_dir, cancel).await;
    });
}

// ---------------------------------------------------------------------------
// Host loop
// ---------------------------------------------------------------------------

async fn run(data_dir: PathBuf, cancel: CancellationToken) {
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
    if !config.auto_start {
        log::write("auto-start is disabled in the config; the service still listens");
    }

    let sddl = pipe::current_user_sddl().unwrap_or_else(|err| {
        log::write(format!("pipe ACL fallback: {err}"));
        "D:(A;;GA;;;SY)(A;;GA;;;BA)".to_string()
    });
    let (viewer_tx, viewer_rx) = mpsc::channel(1);
    tokio::spawn(agent::supervise(
        config.clone(),
        data_dir.clone(),
        viewer_rx,
        sddl.clone(),
        cancel.clone(),
    ));
    tokio::spawn(pipe::serve("ui", pipe::UI_PIPE, sddl, cancel.clone()));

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
                        match viewer_tx.try_send((stream, addr)) {
                            Ok(()) => log::write(format!("viewer queued from {addr}")),
                            Err(_) => log::write(format!(
                                "viewer from {addr} rejected: a session is already active"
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
    // any local user decrypt it.
    config::load_or_create(data_dir)
        .map_err(|err| format!("could not prepare the host config: {err}"))?;
    restrict_data_dir(data_dir)?;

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

/// Restricts `data_dir` (and its files) to SYSTEM and Administrators. SIDs are
/// used instead of localized account names.
fn restrict_data_dir(data_dir: &Path) -> Result<(), String> {
    let output = std::process::Command::new("icacls.exe")
        .arg(data_dir)
        .args([
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
            "/T",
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

fn uninstall() -> Result<(), String> {
    let _ = sc(&["stop", SERVICE_NAME]);
    std::thread::sleep(Duration::from_millis(800));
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
