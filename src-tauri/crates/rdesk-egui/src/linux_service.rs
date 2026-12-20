//! Linux headless host service and session helper.
//!
//! `rdesk --linux-daemon` binds the host listener as a system service, watches
//! logind for the active graphical session (including a display-manager greeter
//! before login), and spawns one session helper as that session's user for
//! each viewer. The helper runs the normal rDesk host session over an inherited
//! socketpair, so it has that user's Wayland/X11/D-Bus environment and can
//! capture the login screen or desktop without running the GUI.
//!
//! The helper requires the host password: there is no interactive approval
//! prompt in a pre-login session, so approval requests are denied.

use std::collections::HashMap;
use std::ffi::CString;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rdesk_core::capture;
use rdesk_core::events::{ApprovalRequest, HostEvents, HostStatusUpdate};
use rdesk_core::host::{self, SessionConfig};
use rdesk_core::io::BoxedIo;
use rdesk_core::relay::{self, RelayConfig, RelayHostEvents};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::config::EguiConfig;

const MAX_VIEWERS: usize = 4;
const SESSION_ENV_KEYS: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "WAYLAND_SOCKET",
    "XDG_RUNTIME_DIR",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "XDG_SESSION_DESKTOP",
    "XDG_SEAT",
    "XDG_VTNR",
    "DESKTOP_SESSION",
    "KDE_FULL_SESSION",
    "KDE_SESSION_VERSION",
    "GNOME_SHELL_SESSION_MODE",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "PATH",
];

fn log(message: impl AsRef<str>) {
    let _ = writeln!(std::io::stderr(), "rdesk-linux-host: {}", message.as_ref());
}

/// Returns `Some(exit_code)` when this process was launched as the Linux
/// service daemon or as its per-session helper, instead of the GUI app.
pub fn maybe_run_cli() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|arg| arg == "--linux-daemon" || arg == "--linux-service")
    {
        let config_path = arg_value(&args, "--config").map(PathBuf::from);
        return Some(match run_daemon(config_path) {
            Ok(()) => 0,
            Err(err) => {
                log(format!("daemon failed: {err}"));
                1
            }
        });
    }
    if args.iter().any(|arg| arg == "--linux-session-agent") {
        let fd =
            arg_value(&args, "--linux-session-agent").and_then(|value| value.parse::<i32>().ok());
        return Some(match fd {
            Some(fd) => match run_session_agent(fd) {
                Ok(()) => 0,
                Err(err) => {
                    log(format!("session helper failed: {err}"));
                    1
                }
            },
            None => {
                log("session helper requires an inherited file descriptor");
                1
            }
        });
    }
    None
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn default_config_path() -> PathBuf {
    if let Ok(path) = std::env::var("RDESK_CONFIG") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    for candidate in ["/etc/rdesk/config.json", "/var/lib/rdesk/config.json"] {
        let path = Path::new(candidate);
        if path.exists() {
            return path.to_path_buf();
        }
    }
    PathBuf::from("/var/lib/rdesk/config.json")
}

fn load_daemon_config(path: Option<PathBuf>) -> Result<(EguiConfig, PathBuf), String> {
    let path = path.unwrap_or_else(default_config_path);
    if !path.exists() {
        let config = EguiConfig::default().validate();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
        }
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|err| format!("could not create {}: {err}", path.display()))?;
        let json = serde_json::to_string_pretty(&config)
            .map_err(|err| format!("could not serialize config: {err}"))?;
        file.write_all(json.as_bytes())
            .map_err(|err| format!("could not write {}: {err}", path.display()))?;
        log(format!(
            "created Linux host config at {} (device id {})",
            path.display(),
            config.id
        ));
        return Ok((config, path));
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|err| format!("could not read {}: {err}", path.display()))?;
    let mut config: EguiConfig = serde_json::from_str(&raw)
        .map_err(|err| format!("invalid config in {}: {err}", path.display()))?;
    config.apply_baked_master();
    let config = config.validate();
    Ok((config, path))
}

fn run_daemon(config_path: Option<PathBuf>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("could not start the Linux host runtime: {err}"))?;
    runtime.block_on(daemon_main(config_path))
}

async fn daemon_main(config_path: Option<PathBuf>) -> Result<(), String> {
    let (config, _path) = load_daemon_config(config_path)?;
    let listener = TcpListener::bind(("0.0.0.0", config.host_port))
        .await
        .map_err(|err| format!("could not listen on port {}: {err}", config.host_port))?;
    let cancel = CancellationToken::new();

    let discovery_cancel = cancel.child_token();
    let discovery_cfg = rdesk_core::discovery::AnnouncementConfig {
        id: config.id.clone(),
        hostname: rdesk_core::util::hostname(),
        port: config.host_port,
        discovery_port: config.discovery_port,
    };
    tokio::spawn(async move {
        if let Err(err) =
            rdesk_core::discovery::announce_loop(discovery_cfg, discovery_cancel).await
        {
            log(format!("LAN discovery unavailable: {err}"));
        }
    });

    let (relay_tx, mut relay_rx) = tokio::sync::mpsc::channel::<(BoxedIo, String)>(4);
    let relay_cfg = RelayConfig::from_settings(&config.relay_url, &config.relay_secret);
    if let Some(relay_cfg) = relay_cfg {
        let relay_cancel = cancel.child_token();
        let relay_id = config.id.clone();
        let hostname = rdesk_core::util::hostname();
        let port = config.host_port;
        let relay_events: Arc<dyn RelayHostEvents> = Arc::new(DaemonRelayEvents);
        tokio::spawn(async move {
            relay::host_loop(
                relay_cfg,
                relay_id,
                hostname,
                rdesk_core::APP_VERSION.to_string(),
                port,
                relay_tx,
                relay_cancel,
                relay_events,
            )
            .await;
        });
    }

    let active = Arc::new(AtomicUsize::new(0));
    let mut shutdown = Box::pin(async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    });

    log(format!(
        "listening on port {} (Linux service mode)",
        config.host_port
    ));

    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = &mut shutdown => {
                cancel.cancel();
                break;
            }
            accepted = listener.accept() => {
                let (stream, addr) = match accepted {
                    Ok(value) => value,
                    Err(err) => {
                        log(format!("accept failed: {err}"));
                        continue;
                    }
                };
                let _ = stream.set_nodelay(true);
                spawn_for_connection(
                    Box::new(stream),
                    addr.to_string(),
                    config.clone(),
                    active.clone(),
                );
            }
            Some((io, peer)) = relay_rx.recv() => {
                spawn_for_connection(io, peer, config.clone(), active.clone());
            }
        }
    }
    log("service stopped");
    Ok(())
}

struct DaemonRelayEvents;

impl RelayHostEvents for DaemonRelayEvents {
    fn online(&self, online: bool) {
        log(if online {
            "relay registered"
        } else {
            "relay disconnected"
        });
    }

    fn log(&self, message: String) {
        log(message);
    }

    fn error(&self, message: String) {
        log(format!("relay error: {message}"));
    }
}

fn spawn_for_connection(io: BoxedIo, peer: String, config: EguiConfig, active: Arc<AtomicUsize>) {
    if active.load(Ordering::Relaxed) >= MAX_VIEWERS {
        log(format!("rejecting {peer}: maximum viewers reached"));
        return;
    }
    let target = match resolve_active_session() {
        Ok(target) => target,
        Err(err) => {
            log(format!("cannot route connection from {peer}: {err}"));
            return;
        }
    };
    active.fetch_add(1, Ordering::Relaxed);
    if let Err(err) = spawn_session_helper(io, config, target, active.clone()) {
        active.fetch_sub(1, Ordering::Relaxed);
        log(format!("could not start session helper for {peer}: {err}"));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionTarget {
    uid: u32,
    gid: u32,
    username: String,
    env: Vec<(String, String)>,
}

fn spawn_session_helper(
    io: BoxedIo,
    config: EguiConfig,
    target: SessionTarget,
    active: Arc<AtomicUsize>,
) -> Result<(), String> {
    let (parent_end, child_end) = StdUnixStream::pair()
        .map_err(|err| format!("could not create helper socketpair: {err}"))?;
    let child_fd = child_end.as_raw_fd();
    // The child needs this descriptor across exec; everything else stays
    // close-on-exec from the standard library.
    if unsafe { libc::fcntl(child_fd, libc::F_SETFD, 0) } != 0 {
        return Err(format!(
            "could not clear close-on-exec: {}",
            std::io::Error::last_os_error()
        ));
    }
    child_end.set_nonblocking(false).ok();
    let exe = std::env::current_exe()
        .map_err(|err| format!("could not locate the rdesk executable: {err}"))?;
    let mut command = Command::new(exe);
    command
        .arg("--linux-session-agent")
        .arg(child_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .env_clear();
    for (key, value) in &target.env {
        command.env(key, value);
    }
    command.env("RDESK_CFG_ID", &config.id);
    command.env("RDESK_CFG_PASSWORD", &config.password);
    command.env("RDESK_CFG_MASTER_PASSWORD", &config.master_password);
    command.env("RDESK_CFG_MONITOR_INDEX", config.monitor_index.to_string());
    command.env("RDESK_CFG_ALLOW_INPUT", "1");
    let uid = target.uid;
    let gid = target.gid;
    let current_uid = unsafe { libc::getuid() };
    let current_gid = unsafe { libc::getgid() };
    if uid != current_uid || gid != current_gid {
        let username = CString::new(target.username.clone())
            .map_err(|_| "session username contains a NUL byte".to_string())?;
        unsafe {
            command.pre_exec(move || {
                if libc::initgroups(username.as_ptr(), gid as libc::gid_t) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::setgid(gid as libc::gid_t) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::setuid(uid as libc::uid_t) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            return Err(format!("could not launch session helper: {err}"));
        }
    };
    // The child owns the inherited descriptor now.
    drop(child_end);
    let parent_std = parent_end;
    parent_std
        .set_nonblocking(true)
        .map_err(|err| format!("could not make the helper socket nonblocking: {err}"))?;
    let mut helper = tokio::net::UnixStream::from_std(parent_std)
        .map_err(|err| format!("could not register the helper socket: {err}"))?;
    std::thread::Builder::new()
        .name("rdesk-child-reaper".to_string())
        .spawn(move || {
            let _ = child.wait();
            active.fetch_sub(1, Ordering::Relaxed);
        })
        .map_err(|err| format!("could not start the helper reaper: {err}"))?;
    tokio::spawn(async move {
        let mut io = io;
        let _ = tokio::io::copy_bidirectional(&mut *io, &mut helper).await;
        let _ = helper.shutdown().await;
    });
    Ok(())
}

/// Finds the currently active graphical session (the login greeter before
/// login, the logged-in desktop after). When the daemon is not root, it uses
/// its own environment so it can also be tested from a desktop terminal.
fn resolve_active_session() -> Result<SessionTarget, String> {
    let current_uid = unsafe { libc::getuid() };
    let current_gid = unsafe { libc::getgid() };
    if current_uid != 0 {
        let mut env = HashMap::new();
        for key in SESSION_ENV_KEYS {
            if let Ok(value) = std::env::var(key) {
                if !value.is_empty() {
                    env.insert((*key).to_string(), value);
                }
            }
        }
        let username = std::env::var("USER")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| passwd_entry(current_uid).map(|entry| entry.0))
            .unwrap_or_else(|| current_uid.to_string());
        fill_session_env(&mut env, current_uid, &username);
        let env = env.into_iter().collect();
        return Ok(SessionTarget {
            uid: current_uid,
            gid: current_gid,
            username,
            env,
        });
    }

    let session_id = active_session_id()?;
    resolve_logind_session(&session_id)
}

fn active_session_id() -> Result<String, String> {
    for seat in ["seat0", "auto"] {
        if let Ok(output) = Command::new("loginctl")
            .args(["show-seat", seat, "-p", "ActiveSession", "--value"])
            .output()
        {
            if output.status.success() {
                let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !id.is_empty() && id != "-" {
                    return Ok(id);
                }
            }
        }
    }
    if let Ok(output) = Command::new("loginctl")
        .args(["list-seats", "--no-legend"])
        .output()
    {
        if output.status.success() {
            if let Some(seat) = String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.split_whitespace().next())
                .next()
            {
                if let Ok(output) = Command::new("loginctl")
                    .args(["show-seat", seat, "-p", "ActiveSession", "--value"])
                    .output()
                {
                    if output.status.success() {
                        let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
                        if !id.is_empty() && id != "-" {
                            return Ok(id);
                        }
                    }
                }
            }
        }
    }
    Err("no active logind session on this seat (systemd-logind is required for pre-login service mode)".to_string())
}

fn resolve_logind_session(session_id: &str) -> Result<SessionTarget, String> {
    let output = Command::new("loginctl")
        .args(["show-session", session_id])
        .output()
        .map_err(|err| format!("could not run loginctl: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "loginctl could not inspect session {session_id}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let props = parse_loginctl_properties(&String::from_utf8_lossy(&output.stdout));
    let leader: u32 = props
        .get("Leader")
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("session {session_id} has no leader process"))?;
    let uid = props
        .get("User")
        .and_then(|value| value.parse::<u32>().ok())
        .or_else(|| {
            std::fs::metadata(format!("/proc/{leader}"))
                .ok()
                .map(|meta| meta.uid())
        })
        .ok_or_else(|| format!("could not determine the user of session {session_id}"))?;
    let gid = std::fs::metadata(format!("/proc/{leader}"))
        .ok()
        .map(|meta| meta.gid())
        .unwrap_or(uid);
    let username = props
        .get("Name")
        .filter(|value| !value.is_empty())
        .cloned()
        .or_else(|| passwd_entry(uid).map(|entry| entry.0))
        .unwrap_or_else(|| uid.to_string());

    let mut env = read_proc_environ(leader).unwrap_or_default();
    if !has_display(&env) {
        if let Some(found) = find_session_environ(uid) {
            for (key, value) in found {
                env.entry(key).or_insert(value);
            }
        }
    }
    let mut filtered = HashMap::new();
    for key in SESSION_ENV_KEYS {
        if let Some(value) = env.get(*key) {
            if !value.is_empty() {
                filtered.insert((*key).to_string(), value.clone());
            }
        }
    }
    fill_session_env(&mut filtered, uid, &username);
    Ok(SessionTarget {
        uid,
        gid,
        username,
        env: filtered.into_iter().collect(),
    })
}

fn parse_loginctl_properties(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .collect()
}

fn read_proc_environ(pid: u32) -> Option<HashMap<String, String>> {
    let bytes = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let mut env = HashMap::new();
    for entry in bytes.split(|byte| *byte == 0) {
        if let Ok(text) = std::str::from_utf8(entry) {
            if let Some((key, value)) = text.split_once('=') {
                env.insert(key.to_string(), value.to_string());
            }
        }
    }
    Some(env)
}

fn has_display(env: &HashMap<String, String>) -> bool {
    env.get("WAYLAND_DISPLAY")
        .is_some_and(|value| !value.is_empty())
        || env.get("DISPLAY").is_some_and(|value| !value.is_empty())
}

fn find_session_environ(uid: u32) -> Option<HashMap<String, String>> {
    let entries = std::fs::read_dir("/proc").ok()?;
    let mut fallback = None;
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_string_lossy().parse::<u32>().ok() else {
            continue;
        };
        let Ok(meta) = std::fs::metadata(format!("/proc/{pid}")) else {
            continue;
        };
        if meta.uid() != uid {
            continue;
        }
        let Some(env) = read_proc_environ(pid) else {
            continue;
        };
        if !has_display(&env) {
            continue;
        }
        if env.contains_key("XDG_RUNTIME_DIR") && env.contains_key("DBUS_SESSION_BUS_ADDRESS") {
            return Some(env);
        }
        if fallback.is_none() {
            fallback = Some(env);
        }
    }
    fallback
}

fn fill_session_env(env: &mut HashMap<String, String>, uid: u32, username: &str) {
    env.entry("XDG_RUNTIME_DIR".to_string())
        .or_insert_with(|| format!("/run/user/{uid}"));
    let runtime = env
        .get("XDG_RUNTIME_DIR")
        .cloned()
        .unwrap_or_else(|| format!("/run/user/{uid}"));
    let bus = env
        .entry("DBUS_SESSION_BUS_ADDRESS".to_string())
        .or_insert_with(|| {
            let socket = format!("{runtime}/bus");
            if Path::new(&socket).exists() {
                format!("unix:path={socket}")
            } else {
                String::new()
            }
        });
    if bus.is_empty() {
        bus.push_str(&format!("unix:path={runtime}/bus"));
    }
    if let Some((_, _, home)) = passwd_entry(uid) {
        env.entry("HOME".to_string()).or_insert(home);
    } else if !env.contains_key("HOME") {
        env.insert("HOME".to_string(), format!("/run/user/{uid}"));
    }
    env.entry("USER".to_string())
        .or_insert_with(|| username.to_string());
    env.entry("LOGNAME".to_string())
        .or_insert_with(|| username.to_string());
    env.entry("PATH".to_string()).or_insert_with(|| {
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".to_string()
    });
    // Keep tools bundled by the service wrapper (for example ffmpeg for
    // hardware H.264) available to the unprivileged session helper.
    if let Ok(daemon_path) = std::env::var("PATH") {
        if !daemon_path.is_empty() {
            let existing = env.get("PATH").cloned().unwrap_or_default();
            let combined = if existing.is_empty() {
                daemon_path
            } else if existing == daemon_path {
                existing
            } else {
                format!("{daemon_path}:{existing}")
            };
            env.insert("PATH".to_string(), combined);
        }
    }
    env.retain(|_, value| !value.is_empty());
}

/// Returns `(username, uid, home)` for a local passwd entry.
fn passwd_entry(uid: u32) -> Option<(String, u32, String)> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    for line in passwd.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() >= 6 && fields[2].parse::<u32>().ok() == Some(uid) {
            return Some((fields[0].to_string(), uid, fields[5].to_string()));
        }
    }
    None
}

fn run_session_agent(fd: i32) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("could not start the session helper runtime: {err}"))?;
    runtime.block_on(session_agent_main(fd))
}

async fn session_agent_main(fd: i32) -> Result<(), String> {
    let std_stream = unsafe { StdUnixStream::from_raw_fd(fd) };
    std_stream
        .set_nonblocking(true)
        .map_err(|err| format!("could not make the session socket nonblocking: {err}"))?;
    let stream = tokio::net::UnixStream::from_std(std_stream)
        .map_err(|err| format!("could not attach the session socket: {err}"))?;
    let io: BoxedIo = Box::new(stream);

    let id = std::env::var("RDESK_CFG_ID").map_err(|_| "missing host ID".to_string())?;
    let password =
        std::env::var("RDESK_CFG_PASSWORD").map_err(|_| "missing host password".to_string())?;
    let master_password = std::env::var("RDESK_CFG_MASTER_PASSWORD")
        .ok()
        .filter(|value| !value.is_empty());
    let monitor_index = std::env::var("RDESK_CFG_MONITOR_INDEX")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let allow_input = std::env::var("RDESK_CFG_ALLOW_INPUT")
        .map(|value| value != "0")
        .unwrap_or(true);

    let monitors = capture::list_monitors()?;
    let monitor = capture::choose_monitor(&monitors, monitor_index)
        .ok_or_else(|| "no display is available for the active session".to_string())?;
    let session_cfg = SessionConfig {
        id,
        password: Arc::new(std::sync::Mutex::new(password)),
        master_password: Arc::new(std::sync::Mutex::new(master_password)),
        hostname: rdesk_core::util::hostname(),
        monitor,
        allow_input: Arc::new(std::sync::atomic::AtomicBool::new(allow_input)),
        view_only: false,
        desktop_following: false,
    };
    let events: Arc<dyn HostEvents> = Arc::new(ServiceAgentEvents);
    let cancel = CancellationToken::new();
    let cancel_signal = cancel.clone();
    tokio::spawn(async move {
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = async {
                if let Some(signal) = sigterm.as_mut() {
                    let _ = signal.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {},
        }
        cancel_signal.cancel();
    });
    host::session(events, session_cfg, io, "linux-service".to_string(), cancel).await
}

struct ServiceAgentEvents;

impl HostEvents for ServiceAgentEvents {
    fn log(&self, message: String) {
        log(message);
    }

    fn error(&self, message: String) {
        log(format!("error: {message}"));
    }

    fn status(&self, update: HostStatusUpdate) {
        match update {
            HostStatusUpdate::Connected {
                peer,
                monitor,
                allow_input,
            } => log(format!(
                "viewer connected: {peer} on {monitor} (input {allow_input})"
            )),
            HostStatusUpdate::Disconnected { .. } => log("viewer disconnected"),
            HostStatusUpdate::Stopped => log("host stopped"),
            HostStatusUpdate::Stats { .. } | HostStatusUpdate::Peer { .. } => {}
        }
    }

    fn open_approval(
        &self,
        request: ApprovalRequest,
    ) -> Result<tokio::sync::oneshot::Receiver<bool>, String> {
        log(format!(
            "denying approval request from {} ({}): service mode requires the host password",
            request.peer, request.name
        ));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = tx.send(false);
        Ok(rx)
    }

    fn close_approval(&self, _request_id: &str) {}

    fn request_update(&self) -> Result<(), String> {
        Err("This Linux host cannot self-update; update rDesk with its package manager".to_string())
    }

    fn request_restart(&self) -> Result<(), String> {
        match rdesk_core::power::request_restart() {
            Ok(()) => {
                log("viewer requested a machine restart; reboot scheduled");
                Ok(())
            }
            Err(err) => {
                log(format!("machine restart failed: {err}"));
                Err(err)
            }
        }
    }

    fn request_windows_update(&self) -> Result<String, String> {
        Err("Windows Update is only available on Windows hosts".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_loginctl_properties() {
        let props = parse_loginctl_properties(
            "Id=c1\nUser=1000\nName=alice\nLeader=4321\nType=wayland\nState=active\n",
        );
        assert_eq!(props.get("User").map(String::as_str), Some("1000"));
        assert_eq!(props.get("Name").map(String::as_str), Some("alice"));
        assert_eq!(props.get("Leader").map(String::as_str), Some("4321"));
    }

    #[test]
    fn session_env_has_runtime_and_bus_defaults() {
        let mut env = HashMap::new();
        fill_session_env(&mut env, 1000, "alice");
        assert_eq!(
            env.get("XDG_RUNTIME_DIR").map(String::as_str),
            Some("/run/user/1000")
        );
        assert_eq!(
            env.get("DBUS_SESSION_BUS_ADDRESS").map(String::as_str),
            Some("unix:path=/run/user/1000/bus")
        );
        assert_eq!(env.get("USER").map(String::as_str), Some("alice"));
    }
}
