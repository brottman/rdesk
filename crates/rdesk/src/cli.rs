//! Headless remote CLI and file commands using the sessionless tools protocol.
//!
//! These commands are meant for diagnostics and troubleshooting from a trusted
//! workstation. Authentication uses a host/master password supplied through a
//! file or environment variable, never the command line.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc as std_mpsc;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;

use rdesk_core::protocol::ClientMsg;
use rdesk_core::util;

use crate::config::{self, Config};
use crate::viewer::{self, ViewerEvent, ViewerHandle, ViewerHello};

const MAX_SHELL_INPUT: usize = 30 * 1024;
const DEFAULT_EXEC_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_GET_TIMEOUT: Duration = Duration::from_secs(300);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(85);
const SHELL_START_TIMEOUT: Duration = Duration::from_secs(20);

const USAGE: &str = "\
Usage:
  rdesk exec [--timeout SECONDS] [--password-file PATH] <target> [--] <command>
  rdesk cli  [--password-file PATH] <target>
  rdesk get  [--timeout SECONDS] [--password-file PATH] <target> <remote-path> [local-path]

Commands use rDesk's authenticated sessionless tools connection (no screen
capture). The remote command runs in PowerShell on Windows hosts and bash on
Linux hosts. Quote the remote command as one argument when it contains spaces
or shell syntax.

Authentication:
  --password-file PATH   read the host or master password from PATH
  RDESK_PASSWORD_FILE    password file path
  RDESK_PASSWORD         password value
  RDESK_MASTER_PASSWORD  fallback password value
  With no password, the host approval prompt is used and its verification code
  is printed to stderr.

Connection:
  The local rDesk config supplies the relay URL and secret. For a target 9-digit
  ID, prefix it with relay: to skip LAN discovery. RDESK_RELAY_URL and
  RDESK_RELAY_SECRET override the local relay settings for this command.

Examples:
  rdesk exec 123456789 -- 'Get-Service sshd'
  rdesk exec relay:123456789 -- 'ipconfig /all'
  rdesk cli 123456789
  rdesk get 123456789 C:/ProgramData/rDesk/logs/service.log
";

#[derive(Debug, Default, Clone)]
struct Options {
    password_file: Option<PathBuf>,
    timeout: Option<Duration>,
}

struct Connection {
    handle: ViewerHandle,
    events: tokio::sync::mpsc::UnboundedReceiver<ViewerEvent>,
    hello: ViewerHello,
}

/// Runs a CLI subcommand when invoked with one of the CLI command names.
/// Returns `None` when this is a normal GUI or Linux service launch.
pub fn maybe_run<I>(args: I) -> Option<i32>
where
    I: IntoIterator<Item = String>,
{
    let args: Vec<String> = args.into_iter().collect();
    let first = args.first()?.as_str();
    if !matches!(first, "exec" | "cli" | "get" | "help" | "--help" | "-h") {
        return None;
    }
    #[cfg(windows)]
    unsafe {
        // rdesk.exe is a GUI-subsystem binary; attach to the invoking terminal
        // so CLI output and exit codes work from PowerShell or a pipe.
        let _ = windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
    let code = match run(&args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("rdesk: {err}");
            1
        }
    };
    Some(code)
}

fn run(args: &[String]) -> Result<i32, String> {
    let command = args.first().map(String::as_str).unwrap_or("help");
    let rest = &args[1..];
    match command {
        "help" | "--help" | "-h" => {
            write_stdout(USAGE)?;
            Ok(0)
        }
        "exec" => {
            let (opts, index) = parse_options(rest)?;
            let target = rest
                .get(index)
                .ok_or_else(|| "exec needs a target and a command".to_string())?;
            let mut command_index = index + 1;
            if rest.get(command_index).is_some_and(|arg| arg == "--") {
                command_index += 1;
            }
            if command_index >= rest.len() {
                return Err("exec needs a remote command after the target".to_string());
            }
            let command = rest[command_index..].join(" ");
            if command.trim().is_empty() {
                return Err("exec needs a non-empty remote command".to_string());
            }
            run_exec(&opts, target, &command)
        }
        "cli" => {
            let (opts, index) = parse_options(rest)?;
            if index + 1 != rest.len() {
                return Err("cli needs exactly one target".to_string());
            }
            run_cli(&opts, &rest[index])
        }
        "get" => {
            let (opts, index) = parse_options(rest)?;
            let target = rest
                .get(index)
                .ok_or_else(|| "get needs a target and a remote path".to_string())?;
            let remote = rest
                .get(index + 1)
                .ok_or_else(|| "get needs a remote path".to_string())?;
            if rest.len() > index + 3 {
                return Err(
                    "get needs a target, a remote path, and an optional local path".to_string(),
                );
            }
            let local = rest.get(index + 2).map(String::as_str);
            run_get(&opts, target, remote, local)
        }
        other => Err(format!("unknown command {other}")),
    }
}

fn parse_options(args: &[String]) -> Result<(Options, usize), String> {
    let mut options = Options::default();
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--password-file" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--password-file needs a path".to_string())?;
                options.password_file = Some(PathBuf::from(value));
                index += 2;
            }
            "--timeout" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--timeout needs a number of seconds".to_string())?;
                let seconds = value
                    .parse::<u64>()
                    .ok()
                    .filter(|seconds| *seconds > 0)
                    .ok_or_else(|| "--timeout must be a positive integer".to_string())?;
                options.timeout = Some(Duration::from_secs(seconds));
                index += 2;
            }
            "--" => {
                index += 1;
                break;
            }
            value if value.starts_with('-') => {
                return Err(format!("unknown option {value}"));
            }
            _ => break,
        }
    }
    Ok((options, index))
}

fn resolve_password(options: &Options) -> Result<String, String> {
    if let Some(path) = options.password_file.as_deref() {
        return read_password_file(path);
    }
    if let Ok(path) = std::env::var("RDESK_PASSWORD_FILE") {
        let path = path.trim();
        if !path.is_empty() {
            return read_password_file(Path::new(path));
        }
    }
    for key in ["RDESK_PASSWORD", "RDESK_MASTER_PASSWORD"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim_end_matches(['\r', '\n']).to_string();
            if !value.is_empty() {
                return Ok(value);
            }
        }
    }
    // An empty password asks the host to show its normal approval prompt.
    Ok(String::new())
}

fn read_password_file(path: &Path) -> Result<String, String> {
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("could not read password file {}: {err}", path.display()))?;
    let password = raw.trim_end_matches(['\r', '\n']).to_string();
    if password.is_empty() {
        return Err(format!("password file {} is empty", path.display()));
    }
    Ok(password)
}

fn load_connection_config() -> Result<Config, String> {
    let mut config = config::load();
    if config.relay_url.trim().is_empty() {
        if let Some((url, secret)) = rdesk_core::baked_relay() {
            config.relay_url = url.to_string();
            config.relay_secret = secret.to_string();
        }
    }
    if let Ok(url) = std::env::var("RDESK_RELAY_URL") {
        let url = url.trim();
        if !url.is_empty() {
            let secret = std::env::var("RDESK_RELAY_SECRET").unwrap_or_default();
            let secret = secret.trim();
            if secret.is_empty() {
                return Err(
                    "RDESK_RELAY_SECRET must be set when RDESK_RELAY_URL is set".to_string(),
                );
            }
            config.relay_url = url.to_string();
            config.relay_secret = secret.to_string();
        }
    }
    Ok(config)
}

fn open_tools(options: &Options, target: &str) -> Result<Connection, String> {
    let password = resolve_password(options)?;
    let config = load_connection_config()?;
    let (mut handle, mut events) = viewer::start(
        target.to_string(),
        password,
        config,
        None,
        true,
        false,
        false,
        None,
        None,
    );
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        match events.try_recv() {
            Ok(ViewerEvent::ApprovalCode(code)) => {
                eprintln!("rdesk: approval required on the host; verification code {code}");
            }
            Ok(ViewerEvent::Hello(hello)) => {
                if !hello.tools {
                    handle.stop();
                    return Err(
                        "this host does not support sessionless CLI/file connections; update rDesk on the host"
                            .to_string(),
                    );
                }
                return Ok(Connection {
                    handle,
                    events,
                    hello,
                });
            }
            Ok(ViewerEvent::Error(message)) => {
                handle.stop();
                return Err(message);
            }
            Ok(ViewerEvent::Closed(reason)) => {
                handle.stop();
                return Err(format!("connection closed: {reason}"));
            }
            Ok(_) => {}
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                return Err("connection ended before the host greeting".to_string());
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
        }
        if Instant::now() >= deadline {
            handle.stop();
            return Err("timed out waiting for the host greeting".to_string());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn start_shell(connection: &mut Connection) -> Result<String, String> {
    if connection.hello.shell.trim().is_empty() {
        return Err("this host does not provide a remote CLI".to_string());
    }
    connection.handle.send(ClientMsg::ShellStart);
    let deadline = Instant::now() + SHELL_START_TIMEOUT;
    loop {
        match connection.events.try_recv() {
            Ok(ViewerEvent::ShellStarted(shell)) => return Ok(shell),
            Ok(ViewerEvent::ShellExited(message)) => {
                return Err(format!("remote CLI failed to start: {message}"));
            }
            Ok(ViewerEvent::Error(message)) => return Err(message),
            Ok(ViewerEvent::Closed(reason)) => {
                return Err(format!("connection closed: {reason}"));
            }
            Ok(ViewerEvent::ApprovalCode(code)) => {
                eprintln!("rdesk: approval required on the host; verification code {code}");
            }
            Ok(_) => {}
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                return Err("connection ended while starting the remote CLI".to_string());
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
        }
        if Instant::now() >= deadline {
            return Err("timed out starting the remote CLI".to_string());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn run_exec(options: &Options, target: &str, command: &str) -> Result<i32, String> {
    let mut connection = open_tools(options, target)?;
    let shell = start_shell(&mut connection)?;
    let timeout = options.timeout.unwrap_or(DEFAULT_EXEC_TIMEOUT);
    let token = format!("__RDESK_EXEC_DONE_{}__", util::random_hex(8));
    let wrapped = wrap_command(&shell, command, &token);
    if wrapped.len() > MAX_SHELL_INPUT {
        connection.handle.send(ClientMsg::ShellStop);
        return Err("remote command is too long for a single shell input".to_string());
    }
    connection.handle.send(ClientMsg::ShellInput { data: wrapped });

    let deadline = Instant::now() + timeout;
    let mut pending = String::new();
    loop {
        match connection.events.try_recv() {
            Ok(ViewerEvent::ShellOutput(data)) => {
                pending.push_str(&data);
                if let Some(position) = pending.find(&token) {
                    let after_token = &pending[position + token.len()..];
                    if let Some(line_end) = after_token.find('\n') {
                        let code = parse_exit_code(&after_token[..line_end])
                            .ok_or_else(|| "the host returned an invalid exit status".to_string())?;
                        write_stdout(strip_wrapper_newline(&pending[..position]))?;
                        connection.handle.send(ClientMsg::ShellStop);
                        connection.handle.send(ClientMsg::Bye);
                        return Ok(code);
                    }
                } else {
                    let keep = token.len() + 16;
                    if pending.len() > keep {
                        let mut split = pending.len() - keep;
                        while !pending.is_char_boundary(split) {
                            split -= 1;
                        }
                        write_stdout(&pending[..split])?;
                        pending.drain(..split);
                    }
                }
            }
            Ok(ViewerEvent::ShellExited(message)) => {
                write_stdout(&pending)?;
                let code = parse_exit_code(&message).unwrap_or(1);
                if parse_exit_code(&message).is_none() {
                    eprintln!("rdesk: remote CLI exited: {message}");
                }
                connection.handle.send(ClientMsg::Bye);
                return Ok(code);
            }
            Ok(ViewerEvent::Error(message)) => return Err(message),
            Ok(ViewerEvent::Closed(reason)) => {
                return Err(format!("connection closed: {reason}"));
            }
            Ok(ViewerEvent::ApprovalCode(code)) => {
                eprintln!("rdesk: approval required on the host; verification code {code}");
            }
            Ok(_) => {}
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                return Err("connection ended while waiting for the command".to_string());
            }
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {}
        }
        if Instant::now() >= deadline {
            write_stdout(&pending)?;
            connection.handle.send(ClientMsg::ShellStop);
            connection.handle.send(ClientMsg::Bye);
            return Err(format!(
                "remote command timed out after {}s",
                timeout.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn wrap_command(shell: &str, command: &str, token: &str) -> String {
    if shell.to_lowercase().contains("power") {
        format!(
            "$LASTEXITCODE = 0; & {{ {command} }}; $__rdesk_ok = $?; if ($LASTEXITCODE -ne 0) {{ $__rdesk_rc = $LASTEXITCODE }} elseif ($__rdesk_ok) {{ $__rdesk_rc = 0 }} else {{ $__rdesk_rc = 1 }}; Write-Output (\"`n{token} $__rdesk_rc\")\n"
        )
    } else {
        format!(
            "( {command}\n ); __rdesk_rc=$?; printf '\\n{token} %d\\n' \"$__rdesk_rc\"\n"
        )
    }
}

fn strip_wrapper_newline(value: &str) -> &str {
    value
        .strip_suffix("\r\n")
        .or_else(|| value.strip_suffix('\n'))
        .unwrap_or(value)
}

fn parse_exit_code(value: &str) -> Option<i32> {
    value.split_whitespace().last()?.parse::<i32>().ok()
}

fn run_cli(options: &Options, target: &str) -> Result<i32, String> {
    let mut connection = open_tools(options, target)?;
    let _shell = start_shell(&mut connection)?;
    let (line_tx, line_rx) = std_mpsc::channel::<Option<String>>();
    thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if line_tx.send(Some(line.clone())).is_err() {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = line_tx.send(None);
    });

    let mut exit: Option<Result<i32, String>> = None;
    let mut stdin_eof: Option<Instant> = None;
    let mut last_activity = Instant::now();
    loop {
        while exit.is_none() {
            match connection.events.try_recv() {
                Ok(ViewerEvent::ShellOutput(data)) => {
                    write_stdout(&data)?;
                    last_activity = Instant::now();
                }
                Ok(ViewerEvent::ShellExited(message)) => {
                    let code = parse_exit_code(&message).unwrap_or(1);
                    if code != 0 || parse_exit_code(&message).is_none() {
                        eprintln!("rdesk: {message}");
                    }
                    exit = Some(Ok(code));
                }
                Ok(ViewerEvent::Error(message)) => exit = Some(Err(message)),
                Ok(ViewerEvent::Closed(reason)) => {
                    exit = Some(if reason == "Disconnected" {
                        Ok(0)
                    } else {
                        Err(format!("connection closed: {reason}"))
                    });
                }
                Ok(ViewerEvent::ApprovalCode(code)) => {
                    eprintln!("rdesk: approval required on the host; verification code {code}");
                }
                Ok(ViewerEvent::Info(message)) => eprintln!("rdesk: {message}"),
                Ok(ViewerEvent::FileOpDone(error)) if !error.is_empty() => {
                    eprintln!("rdesk: {error}");
                }
                Ok(_) => {}
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    exit = Some(Err("connection ended".to_string()));
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
            }
        }
        if exit.is_some() {
            break;
        }
        if stdin_eof.is_none() {
            loop {
                match line_rx.try_recv() {
                    Ok(Some(line)) => {
                        let data = if line.ends_with('\n') {
                            line
                        } else {
                            format!("{line}\n")
                        };
                        if let Err(err) = send_shell_data(&connection.handle, &data) {
                            exit = Some(Err(err));
                            break;
                        }
                        last_activity = Instant::now();
                    }
                    Ok(None) | Err(std_mpsc::TryRecvError::Disconnected) => {
                        connection.handle.send(ClientMsg::ShellEof);
                        stdin_eof = Some(Instant::now());
                        last_activity = Instant::now();
                        break;
                    }
                    Err(std_mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if exit.is_some() {
            break;
        }
        // New hosts exit naturally after `ShellEof`; older hosts ignore it, so
        // fall back to stopping the shell after a quiet period.
        if stdin_eof.is_some()
            && last_activity.elapsed() >= Duration::from_secs(5)
        {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    connection.handle.send(ClientMsg::ShellStop);
    connection.handle.send(ClientMsg::Bye);
    exit.unwrap_or(Ok(0))
}

fn send_shell_data(handle: &ViewerHandle, data: &str) -> Result<(), String> {
    let mut offset = 0usize;
    while offset < data.len() {
        let mut end = (offset + MAX_SHELL_INPUT).min(data.len());
        while end > offset && !data.is_char_boundary(end) {
            end -= 1;
        }
        if end == offset {
            return Err("could not split shell input".to_string());
        }
        handle.send(ClientMsg::ShellInput {
            data: data[offset..end].to_string(),
        });
        offset = end;
    }
    Ok(())
}

fn run_get(
    options: &Options,
    target: &str,
    remote_path: &str,
    local_path: Option<&str>,
) -> Result<i32, String> {
    let mut connection = open_tools(options, target)?;
    let transfer_id = 1u64;
    connection.handle.send(ClientMsg::FileDownload {
        transfer_id,
        path: remote_path.to_string(),
    });
    let timeout = options.timeout.unwrap_or(DEFAULT_GET_TIMEOUT);
    let deadline = Instant::now() + timeout;
    let mut destination: Option<PathBuf> = None;
    let mut writer: Option<BufWriter<File>> = None;
    loop {
        loop {
            match connection.events.try_recv() {
                Ok(event) => match event {
                ViewerEvent::FileStart {
                    transfer_id: id,
                    name,
                    size: _,
                } if id == transfer_id => {
                    let name = sanitize_local_name(&name, remote_path);
                    let path = resolve_local_path(local_path, &name);
                    if let Some(parent) = path.parent() {
                        if !parent.as_os_str().is_empty() {
                            fs::create_dir_all(parent).map_err(|err| {
                                format!("could not create {}: {err}", parent.display())
                            })?;
                        }
                    }
                    let file = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .open(&path)
                        .map_err(|err| format!("could not create {}: {err}", path.display()))?;
                    writer = Some(BufWriter::with_capacity(256 * 1024, file));
                    destination = Some(path);
                }
                ViewerEvent::FileChunk {
                    transfer_id: id,
                    data,
                } if id == transfer_id => {
                    let chunks = [data];
                    if let Err(err) =
                        write_download_chunks(&mut writer, &chunks, destination.as_deref())
                    {
                        drop(writer.take());
                        remove_partial(destination.as_deref());
                        connection
                            .handle
                            .send(ClientMsg::FileTransferCancel { transfer_id });
                        return Err(err);
                    }
                    connection.handle.send(ClientMsg::FileAck {
                        transfer_id,
                        count: 1,
                    });
                }
                ViewerEvent::FileChunks {
                    transfer_id: id,
                    chunks,
                } if id == transfer_id => {
                    let count = chunks.len() as u32;
                    if let Err(err) =
                        write_download_chunks(&mut writer, &chunks, destination.as_deref())
                    {
                        drop(writer.take());
                        remove_partial(destination.as_deref());
                        connection
                            .handle
                            .send(ClientMsg::FileTransferCancel { transfer_id });
                        return Err(err);
                    }
                    if count > 0 {
                        connection.handle.send(ClientMsg::FileAck {
                            transfer_id,
                            count,
                        });
                    }
                }
                ViewerEvent::FileDone {
                    transfer_id: id,
                    error,
                } if id == transfer_id => {
                    if !error.is_empty() {
                        drop(writer.take());
                        remove_partial(destination.as_deref());
                        return Err(error);
                    }
                    let Some(mut output) = writer.take() else {
                        return Err("the host finished the download before starting it".to_string());
                    };
                    if let Err(err) = output.flush() {
                        drop(output);
                        remove_partial(destination.as_deref());
                        return Err(format!("could not finish the download: {err}"));
                    }
                    drop(output);
                    let path = destination
                        .clone()
                        .ok_or_else(|| "the host did not announce a destination".to_string())?;
                    connection.handle.send(ClientMsg::Bye);
                    eprintln!("rdesk: saved {remote_path} to {}", path.display());
                    return Ok(0);
                }
                ViewerEvent::Error(message) => {
                    drop(writer.take());
                    remove_partial(destination.as_deref());
                    return Err(message);
                }
                ViewerEvent::Closed(reason) => {
                    drop(writer.take());
                    remove_partial(destination.as_deref());
                    return Err(format!("connection closed: {reason}"));
                }
                ViewerEvent::ApprovalCode(code) => {
                    eprintln!("rdesk: approval required on the host; verification code {code}");
                }
                _ => {}
                },
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    drop(writer.take());
                    remove_partial(destination.as_deref());
                    return Err("connection ended during the download".to_string());
                }
            }
        }
        if Instant::now() >= deadline {
            drop(writer.take());
            connection
                .handle
                .send(ClientMsg::FileTransferCancel { transfer_id });
            remove_partial(destination.as_deref());
            return Err(format!(
                "download timed out after {}s",
                timeout.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn write_download_chunks(
    writer: &mut Option<BufWriter<File>>,
    chunks: &[String],
    destination: Option<&Path>,
) -> Result<(), String> {
    let Some(writer) = writer.as_mut() else {
        return Err("the host sent file data before the download started".to_string());
    };
    let display = destination
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "download".to_string());
    for data in chunks {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.as_bytes())
            .map_err(|err| format!("invalid download chunk: {err}"))?;
        writer
            .write_all(&bytes)
            .map_err(|err| format!("could not write {display}: {err}"))?;
    }
    Ok(())
}

fn remove_partial(destination: Option<&Path>) {
    if let Some(path) = destination {
        let _ = fs::remove_file(path);
    }
}

fn sanitize_local_name(host_name: &str, remote_path: &str) -> String {
    let candidate = host_name.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if candidate.is_empty() || candidate == "." || candidate == ".." {
        let fallback = remote_path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("download")
            .trim();
        if fallback.is_empty() || fallback == "." || fallback == ".." {
            "download".to_string()
        } else {
            fallback.to_string()
        }
    } else {
        candidate.to_string()
    }
}

fn resolve_local_path(local_path: Option<&str>, name: &str) -> PathBuf {
    match local_path {
        Some(path) => {
            let path = PathBuf::from(path);
            if path.is_dir() {
                path.join(name)
            } else {
                path
            }
        }
        None => PathBuf::from(name),
    }
}

fn write_stdout(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|_| stdout.flush())
        .map_err(|err| format!("could not write output: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_parsing_stops_at_target() {
        let args = vec![
            "--timeout".to_string(),
            "30".to_string(),
            "--password-file".to_string(),
            "/tmp/pw".to_string(),
            "123456789".to_string(),
            "--".to_string(),
            "echo hi".to_string(),
        ];
        let (options, index) = parse_options(&args).expect("parse");
        assert_eq!(options.timeout, Some(Duration::from_secs(30)));
        assert_eq!(options.password_file, Some(PathBuf::from("/tmp/pw")));
        assert_eq!(index, 4);
        assert_eq!(&args[index], "123456789");
    }

    #[test]
    fn wrappers_carry_the_done_token() {
        let bash = wrap_command("bash", "echo hi", "TOKEN");
        assert!(bash.contains("TOKEN %d"));
        assert!(bash.contains("( echo hi"));
        let ps = wrap_command("PowerShell", "Get-ChildItem", "TOKEN");
        assert!(ps.contains("TOKEN $__rdesk_rc"));
        assert!(ps.contains("Get-ChildItem"));
    }

    #[test]
    fn exit_code_parsing_handles_messages_and_status_lines() {
        assert_eq!(parse_exit_code(" 0"), Some(0));
        assert_eq!(parse_exit_code(" 42\r"), Some(42));
        assert_eq!(parse_exit_code("bash exited with code 7"), Some(7));
        assert_eq!(parse_exit_code("PowerShell exited with code -1"), Some(-1));
        assert_eq!(parse_exit_code("failed to start"), None);
    }

    #[test]
    fn local_filenames_are_sanitized() {
        assert_eq!(
            sanitize_local_name("service.log", "C:/logs/service.log"),
            "service.log"
        );
        assert_eq!(
            sanitize_local_name("", "C:\\logs\\service.log"),
            "service.log"
        );
        assert_eq!(
            sanitize_local_name("..", "C:/logs/service.log"),
            "service.log"
        );
    }
}
