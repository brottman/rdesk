//! Temporary probe for the rDesk service work.
//!
//! It exists to answer one question on real hardware: can a SYSTEM process
//! placed in the console session capture the active desktop (Windows Graphics
//! Capture on Default, GDI on Winlogon/SecureDesktop) and inject input?
//!
//! Modes:
//!   --probe            capture from the current context and log results
//!   --service          run as a Windows service, launch --probe in the console
//!                      session as SYSTEM, then stop
//!   --out <dir>        output directory (default C:\ProgramData\rDeskProbe)
//!   --inject           also move the pointer with SendInput and restore it
//!
//! This is diagnostic code, not part of the shipped app.

#![cfg(windows)]

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, DuplicateTokenEx, LookupPrivilegeValueW, SetTokenInformation,
    SecurityImpersonation, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_ALL_ACCESS, TOKEN_PRIVILEGES, TOKEN_QUERY, TokenPrimary, TokenSessionId,
};
use windows_sys::Win32::System::RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetProcessWindowStation, GetThreadDesktop, GetUserObjectInformationW,
    OpenInputDesktop, SetThreadDesktop, DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP,
    DESKTOP_WRITEOBJECTS, UOI_NAME,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    OpenProcessToken, CREATE_UNICODE_ENVIRONMENT, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};

use rdesk_core::capture::{enable_dpi_awareness, list_monitors, CaptureSession, LiveSettings, Monitor};
use rdesk_core::input::InputState;
use rdesk_core::protocol::{CaptureSettings, ClientMsg};

const SERVICE_NAME: &str = "rdesk-probe-temp";
const DEFAULT_OUT: &str = r"C:\ProgramData\rDeskProbe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static OUT_DIR: OnceLock<PathBuf> = OnceLock::new();
static INJECT: AtomicBool = AtomicBool::new(false);

fn main() {
    enable_dpi_awareness();

    let args: Vec<String> = std::env::args().collect();
    let out = out_dir(&args);
    let inject = args.iter().any(|arg| arg == "--inject");
    let _ = fs::create_dir_all(&out);

    if args.iter().any(|arg| arg == "--service") {
        let _ = OUT_DIR.set(out);
        INJECT.store(inject, Ordering::Relaxed);
        if let Err(err) = run_service() {
            log(
                OUT_DIR.get().expect("out dir"),
                format!("service dispatcher failed: {err}"),
            );
        }
        return;
    }

    if args.iter().any(|arg| arg == "--probe") {
        let desktop = arg_value(&args, "--desktop").unwrap_or_else(|| "default".to_string());
        let watch = arg_value(&args, "--watch")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        run_probe(&out, inject, &desktop, watch);
        return;
    }

    if args.iter().any(|arg| arg == "--viewer") {
        let target = arg_value(&args, "--target")
            .unwrap_or_else(|| "127.0.0.1:47100".to_string());
        let password = arg_value(&args, "--password").unwrap_or_default();
        let relay = match (
            arg_value(&args, "--relay-url"),
            arg_value(&args, "--relay-secret"),
        ) {
            (Some(url), Some(secret)) => {
                match rdesk_core::relay::RelayConfig::from_settings(&url, &secret) {
                    Some(cfg) => Some(cfg),
                    None => {
                        eprintln!("invalid --relay-url");
                        return;
                    }
                }
            }
            _ => None,
        };
        let runtime = match tokio::runtime::Runtime::new() {
            Ok(runtime) => runtime,
            Err(err) => {
                eprintln!("could not create the runtime: {err}");
                return;
            }
        };
        runtime.block_on(run_viewer(&target, &password, &out, relay));
        return;
    }

    println!("rdesk-probe: use --probe, --viewer, or install as a service with --service");
}

async fn run_viewer(
    target: &str,
    password: &str,
    out: &Path,
    relay: Option<rdesk_core::relay::RelayConfig>,
) {
    use rdesk_core::crypto::{self, ChannelCrypto, KIND_FRAME, KIND_JSON};
    use rdesk_core::io::BoxedIo;
    use rdesk_core::protocol::{ClientMsg, ServerMsg};
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpStream;

    let mut stream: BoxedIo =
        if let (Some(id), Some(cfg)) = (rdesk_core::util::normalize_id(target), relay.as_ref()) {
            log(out, format!("viewer connecting through relay to {id}"));
            match rdesk_core::relay::connect(cfg, &id).await {
                Ok(stream) => Box::new(stream),
                Err(err) => {
                    log(out, format!("viewer relay connect failed: {err}"));
                    return;
                }
            }
        } else {
            log(out, format!("viewer connecting to {target}"));
            match TcpStream::connect(target).await {
                Ok(stream) => Box::new(stream),
                Err(err) => {
                    log(out, format!("viewer connect failed: {err}"));
                    return;
                }
            }
        };
    let intro = match crypto::read_intro(&mut stream).await {
        Ok(intro) => intro,
        Err(err) => {
            log(out, format!("viewer intro failed: {err}"));
            return;
        }
    };
    let key = match crypto::password_viewer_finish(&mut stream, password, &intro).await {
        Ok(key) => key,
        Err(err) => {
            log(out, format!("viewer auth failed: {err}"));
            return;
        }
    };
    let channel = ChannelCrypto::new(&key);

    let (kind, data) = match crypto::read_record(&mut stream, &channel).await {
        Ok(record) => record,
        Err(err) => {
            log(out, format!("viewer hello failed: {err}"));
            return;
        }
    };
    if kind != KIND_JSON {
        log(out, "viewer expected a JSON hello");
        return;
    }
    if let Ok(ServerMsg::Hello {
        hostname, width, height, ..
    }) = serde_json::from_slice(&data)
    {
        log(
            out,
            format!("viewer hello: {hostname} {width}x{height}"),
        );
    }

    let start = ClientMsg::Start {
        fps: 15,
        quality: 70,
        max_width: 1600,
        name: "probe-viewer".to_string(),
        cursor: false,
        partial: false,
        video: false,
        file_v2: false,
        file_v3: false,
        view_only: false,
    };
    let json = match serde_json::to_vec(&start) {
        Ok(json) => json,
        Err(err) => {
            log(out, format!("viewer start encode failed: {err}"));
            return;
        }
    };
    if let Err(err) = crypto::write_record(&mut stream, &channel, KIND_JSON, &json).await {
        log(out, format!("viewer start failed: {err}"));
        return;
    }

    let mut frames = 0u32;
    let mut saved = 0u32;
    let mut last_save = Instant::now() - Duration::from_secs(1);
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let record = tokio::time::timeout(
            Duration::from_secs(8),
            crypto::read_record(&mut stream, &channel),
        )
        .await;
        match record {
            Ok(Ok((KIND_JSON, data))) => {
                if let Ok(ServerMsg::Stats {
                    fps,
                    kbps,
                    width,
                    height,
                    ..
                }) = serde_json::from_slice(&data)
                {
                    log(
                        out,
                        format!("viewer stats: {fps} fps {kbps} kbps {width}x{height}"),
                    );
                }
            }
            Ok(Ok((KIND_FRAME, data))) => {
                frames += 1;
                if last_save.elapsed() >= Duration::from_secs(1) {
                    saved += 1;
                    last_save = Instant::now();
                    let path = out.join(format!("viewer-{saved}.jpg"));
                    let _ = fs::write(&path, &data);
                    log(out, format!("viewer frame {saved}: {} bytes", data.len()));
                }
            }
            _ => break,
        }
    }

    // Exercise the SYSTEM agent's dedicated input thread.
    let mut before: POINT = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut before);
    }
    let pointer = ClientMsg::Pointer { x: 0.5, y: 0.5 };
    if let Ok(json) = serde_json::to_vec(&pointer) {
        let _ = crypto::write_record(&mut stream, &channel, KIND_JSON, &json).await;
        std::thread::sleep(Duration::from_millis(500));
        let mut after: POINT = POINT { x: 0, y: 0 };
        unsafe {
            GetCursorPos(&mut after);
        }
        log(
            out,
            format!(
                "viewer pointer: cursor {}x{} -> {}x{}",
                before.x, before.y, after.x, after.y
            ),
        );
        unsafe {
            SetCursorPos(before.x, before.y);
        }
    }

    if let Ok(json) = serde_json::to_vec(&ClientMsg::Bye) {
        let _ = crypto::write_record(&mut stream, &channel, KIND_JSON, &json).await;
    }
    let _ = stream.shutdown().await;
    log(out, format!("viewer done with {frames} frames"));
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn out_dir(args: &[String]) -> PathBuf {
    args.iter()
        .position(|arg| arg == "--out")
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_OUT))
}

// ---------------------------------------------------------------------------
// Probe (runs in the console session)
// ---------------------------------------------------------------------------

fn run_probe(out: &Path, inject: bool, desktop: &str, watch: u64) {
    log(out, format!("probe start (desktop={desktop}, watch={watch})"));
    if watch > 0 {
        run_watch(out, watch);
        return;
    }
    log(
        out,
        format!(
            "session={} user={}",
            current_session(),
            std::env::var("USERNAME").unwrap_or_else(|_| "?".to_string()),
        ),
    );
    log(out, format!("active desktop (before): {}", input_desktop_name()));
    log(out, format!("initial thread desktop: {}", thread_desktop_name()));
    log(out, format!("process window station: {}", process_window_station_name()));

    let monitors = list_monitors().unwrap_or_default();
    for monitor in &monitors {
        log(
            out,
            format!(
                "monitor {} {} {}x{} at {},{} primary={}",
                monitor.index, monitor.name, monitor.width, monitor.height, monitor.x, monitor.y,
                monitor.primary
            ),
        );
    }

    if let Some(monitor) = monitors.first() {
        probe_wgc(out, monitor);
    } else {
        log(out, "WGC skipped: no monitor enumerated");
    }

    if inject {
        if let Some(monitor) = monitors.first() {
            probe_input_raw(out);
            probe_input(out, monitor, "before-gdi");
            probe_input_fresh_thread(out);
        }
    }

    probe_gdi(out, &monitors);

    if inject {
        if let Some(monitor) = monitors.first() {
            probe_input(out, monitor, "after-gdi");
        }
    }

    log(out, format!("sas policy: {}", sas_policy()));
    log(out, format!("active desktop (after): {}", input_desktop_name()));
    let _ = fs::write(out.join("done.txt"), "done");
    log(out, "probe done");
}

fn run_watch(out: &Path, seconds: u64) {
    log(out, format!("watch start ({seconds}s)"));
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut secure = false;
    while Instant::now() < deadline {
        let desktop = input_desktop_name();
        log(out, format!("watched desktop: {desktop}"));
        if desktop != "Default" {
            let monitors = list_monitors().unwrap_or_default();
            probe_gdi(out, &monitors);
            probe_input_fresh_thread(out);
            secure = true;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    log(
        out,
        if secure {
            "watch done: secure desktop captured"
        } else {
            "watch done: the desktop never left Default"
        },
    );
    let _ = fs::write(out.join("done.txt"), "done");
    log(out, "probe done");
}

fn probe_wgc(out: &Path, monitor: &Monitor) {
    log(out, "WGC capture start");
    let live = Arc::new(LiveSettings::new(CaptureSettings::clamped(15, 70, 1600)));
    let mut session = match CaptureSession::start(monitor, live) {
        Ok(session) => session,
        Err(err) => {
            log(out, format!("WGC start failed: {err}"));
            return;
        }
    };
    let Some(frames) = session.take_frames() else {
        log(out, "WGC frame receiver missing");
        session.stop();
        return;
    };
    match frames.recv_timeout(Duration::from_secs(6)) {
        Ok(frame) => {
            let _ = fs::write(out.join("wgc.jpg"), &frame.jpeg);
            log(
                out,
                format!(
                    "WGC ok: {}x{} jpeg={} bytes",
                    frame.width,
                    frame.height,
                    frame.jpeg.len()
                ),
            );
        }
        Err(err) => log(out, format!("WGC frame wait failed: {err}")),
    }
    session.stop();
}

fn probe_gdi(out: &Path, monitors: &[Monitor]) {
    log(out, "GDI capture start");
    unsafe {
        let desktop = OpenInputDesktop(
            0,
            0,
            DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS | DESKTOP_SWITCHDESKTOP,
        );
        if desktop.is_null() {
            log(
                out,
                format!(
                    "OpenInputDesktop failed: {}",
                    std::io::Error::last_os_error()
                ),
            );
            return;
        }
        let name = desktop_name(desktop);
        log(out, format!("GDI desktop: {name}"));
        if SetThreadDesktop(desktop) == 0 {
            log(
                out,
                format!(
                    "SetThreadDesktop failed: {}",
                    std::io::Error::last_os_error()
                ),
            );
            CloseDesktop(desktop);
            return;
        }

        // The active desktop can have different monitor geometry (logon/UAC).
        let active_monitors = list_monitors().unwrap_or_else(|_| monitors.to_vec());
        let Some(monitor) = active_monitors.first() else {
            log(out, "GDI skipped: no monitor on the active desktop");
            CloseDesktop(desktop);
            return;
        };
        let width = monitor.width.max(1) as i32;
        let height = monitor.height.max(1) as i32;

        let screen = GetDC(null_mut());
        if screen.is_null() {
            log(out, "GetDC failed");
            CloseDesktop(desktop);
            return;
        }
        let memory = CreateCompatibleDC(screen);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let mut bits: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            log(out, "CreateDIBSection failed");
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            CloseDesktop(desktop);
            return;
        }

        let previous = SelectObject(memory, bitmap);
        let copied = BitBlt(
            memory,
            0,
            0,
            width,
            height,
            screen,
            monitor.x,
            monitor.y,
            SRCCOPY,
        );
        if copied == 0 {
            log(
                out,
                format!("BitBlt failed: {}", std::io::Error::last_os_error()),
            );
        } else {
            let len = width as usize * height as usize * 4;
            let pixels = std::slice::from_raw_parts(bits as *const u8, len);
            let lit = pixels
                .chunks_exact(4)
                .filter(|pixel| pixel[0] > 8 || pixel[1] > 8 || pixel[2] > 8)
                .count();
            let _ = write_ppm(&out.join("gdi.ppm"), width as u32, height as u32, pixels);
            log(
                out,
                format!(
                    "GDI ok: {width}x{height} nonblack={} of {}",
                    lit,
                    width * height
                ),
            );
        }

        SelectObject(memory, previous);
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(null_mut(), screen);
        CloseDesktop(desktop);
    }
}

fn probe_input_raw(out: &Path) {
    unsafe {
        let mut before: POINT = zeroed();
        GetCursorPos(&mut before);
        let mut relative: INPUT = zeroed();
        relative.r#type = INPUT_MOUSE;
        relative.Anonymous = INPUT_0 {
            mi: MOUSEINPUT {
                dx: 20,
                dy: 20,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        };
        let sent = SendInput(1, &relative, size_of::<INPUT>() as i32);
        let error = std::io::Error::last_os_error();
        std::thread::sleep(Duration::from_millis(150));
        let mut after: POINT = zeroed();
        GetCursorPos(&mut after);
        log(
            out,
            format!(
                "raw SendInput: sent={sent} err={error:?} {}x{} -> {}x{}",
                before.x, before.y, after.x, after.y
            ),
        );
        SetCursorPos(before.x, before.y);
    }
}

fn probe_input_fresh_thread(out: &Path) {
    let out = out.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("probe-input".to_string())
        .spawn(move || unsafe {
            // 0x01FF = DESKTOP_ALL_ACCESS.
            let desktop = OpenInputDesktop(0, 0, 0x01FF);
            if desktop.is_null() {
                log(
                    &out,
                    format!(
                        "fresh thread: OpenInputDesktop failed: {}",
                        std::io::Error::last_os_error()
                    ),
                );
                return;
            }
            let name = desktop_name(desktop);
            let set = SetThreadDesktop(desktop);
            let set_error = std::io::Error::last_os_error();
            let mut before: POINT = zeroed();
            GetCursorPos(&mut before);
            let mut relative: INPUT = zeroed();
            relative.r#type = INPUT_MOUSE;
            relative.Anonymous = INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 20,
                    dy: 20,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            };
            let sent = SendInput(1, &relative, size_of::<INPUT>() as i32);
            let error = std::io::Error::last_os_error();
            std::thread::sleep(Duration::from_millis(150));
            let mut after: POINT = zeroed();
            GetCursorPos(&mut after);
            log(
                &out,
                format!(
                    "fresh thread: desktop={name} set={set} set_err={set_error:?} sent={sent} err={error:?} {}x{} -> {}x{}",
                    before.x, before.y, after.x, after.y
                ),
            );
            SetCursorPos(before.x, before.y);
            CloseDesktop(desktop);
        })
        .and_then(|handle| handle.join().map_err(|_| std::io::Error::other("join")))
        .ok();
}

fn probe_input(out: &Path, monitor: &Monitor, phase: &str) {
    unsafe {
        let desktop = OpenInputDesktop(
            0,
            0,
            DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS | DESKTOP_SWITCHDESKTOP,
        );
        if desktop.is_null() {
            log(
                out,
                format!(
                    "{phase}: OpenInputDesktop failed: {}",
                    std::io::Error::last_os_error()
                ),
            );
            return;
        }
        let name = desktop_name(desktop);
        if SetThreadDesktop(desktop) == 0 {
            log(
                out,
                format!(
                    "{phase}: SetThreadDesktop failed: {}",
                    std::io::Error::last_os_error()
                ),
            );
            CloseDesktop(desktop);
            return;
        }

        let mut before: POINT = zeroed();
        GetCursorPos(&mut before);
        let mut input = InputState::new(monitor.clone());
        let absolute = input.apply(&ClientMsg::Pointer { x: 0.5, y: 0.5 });
        std::thread::sleep(Duration::from_millis(150));
        let mut after_absolute: POINT = zeroed();
        GetCursorPos(&mut after_absolute);

        // Also try a plain relative MOUSEEVENTF_MOVE, which avoids the
        // absolute/virtual-desktop coordinate path.
        let mut relative: INPUT = zeroed();
        relative.r#type = INPUT_MOUSE;
        relative.Anonymous = INPUT_0 {
            mi: MOUSEINPUT {
                dx: 20,
                dy: 20,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        };
        let sent = SendInput(1, &relative, size_of::<INPUT>() as i32);
        let error = std::io::Error::last_os_error();
        std::thread::sleep(Duration::from_millis(150));
        let mut after_relative: POINT = zeroed();
        GetCursorPos(&mut after_relative);

        log(
            out,
            format!(
                "{phase}: desktop={name} absolute={absolute:?} {}x{} -> {}x{}; relative sent={sent} err={error:?} -> {}x{}",
                before.x,
                before.y,
                after_absolute.x,
                after_absolute.y,
                after_relative.x,
                after_relative.y
            ),
        );
        SetCursorPos(before.x, before.y);
        CloseDesktop(desktop);
    }
}

unsafe fn desktop_name(desktop: *mut c_void) -> String {
    let mut buffer = [0u16; 256];
    let mut needed = 0u32;
    let ok = GetUserObjectInformationW(
        desktop,
        UOI_NAME,
        buffer.as_mut_ptr() as *mut c_void,
        (buffer.len() * size_of::<u16>()) as u32,
        &mut needed,
    );
    if ok == 0 {
        return "unknown".to_string();
    }
    let units = (needed as usize / size_of::<u16>()).saturating_sub(1);
    String::from_utf16_lossy(&buffer[..units])
}

fn thread_desktop_name() -> String {
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        if desktop.is_null() {
            return format!("GetThreadDesktop failed: {}", std::io::Error::last_os_error());
        }
        desktop_name(desktop)
    }
}

fn process_window_station_name() -> String {
    unsafe {
        let station = GetProcessWindowStation();
        if station.is_null() {
            return format!(
                "GetProcessWindowStation failed: {}",
                std::io::Error::last_os_error()
            );
        }
        desktop_name(station)
    }
}

fn input_desktop_name() -> String {
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return format!(
                "OpenInputDesktop failed: {}",
                std::io::Error::last_os_error()
            );
        }
        let name = desktop_name(desktop);
        CloseDesktop(desktop);
        name
    }
}

fn write_ppm(path: &Path, width: u32, height: u32, bgra: &[u8]) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(32 + width as usize * height as usize * 3);
    out.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
    for pixel in bgra.chunks_exact(4) {
        out.push(pixel[2]);
        out.push(pixel[1]);
        out.push(pixel[0]);
    }
    fs::write(path, out)
}

fn sas_policy() -> String {
    let output = std::process::Command::new("reg.exe")
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System",
            "/v",
            "SoftwareSASGeneration",
        ])
        .output();
    match output {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if text.is_empty() {
                "not set (services cannot send SAS)".to_string()
            } else {
                text
            }
        }
        Err(err) => format!("query failed: {err}"),
    }
}

// ---------------------------------------------------------------------------
// Service (runs as SYSTEM in session 0)
// ---------------------------------------------------------------------------

fn run_service() -> Result<(), String> {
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
        return Err(format!(
            "StartServiceCtrlDispatcherW failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let name = wide(SERVICE_NAME);
    let handle = RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(service_handler), null());
    report(handle, SERVICE_START_PENDING, 0, 5000);

    let out = OUT_DIR.get().cloned().unwrap_or_else(|| PathBuf::from(DEFAULT_OUT));
    log(&out, "service start");
    log(
        &out,
        format!(
            "service session={} user={}",
            current_session(),
            std::env::var("USERNAME").unwrap_or_else(|_| "?".to_string())
        ),
    );

    match launch_probe_in_console(
        &out,
        INJECT.load(Ordering::Relaxed),
        arg_value(&std::env::args().collect::<Vec<_>>(), "--desktop")
            .unwrap_or_else(|| "default".to_string())
            .as_str(),
        arg_value(&std::env::args().collect::<Vec<_>>(), "--watch")
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0),
    ) {
        Ok(pid) => log(
            &out,
            format!(
                "launched probe pid={pid} in console session {}",
                WTSGetActiveConsoleSessionId()
            ),
        ),
        Err(err) => log(&out, format!("launch failed: {err}")),
    }

    report(handle, SERVICE_RUNNING, SERVICE_ACCEPT_STOP, 0);
    std::thread::sleep(Duration::from_secs(12));
    report(handle, SERVICE_STOPPED, 0, 0);
}

unsafe extern "system" fn service_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    if control == SERVICE_CONTROL_STOP {
        return 0;
    }
    0
}

unsafe fn report(
    handle: SERVICE_STATUS_HANDLE,
    state: u32,
    accepted: u32,
    wait_hint: u32,
) {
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

fn launch_probe_in_console(
    out: &Path,
    inject: bool,
    desktop: &str,
    watch: u64,
) -> Result<u32, String> {
    unsafe {
        enable_privilege("SeAssignPrimaryTokenPrivilege");
        enable_privilege("SeIncreaseQuotaPrivilege");
        enable_privilege("SeTcbPrivilege");
        enable_privilege("SeDebugPrivilege");

        let session = WTSGetActiveConsoleSessionId();
        if session == u32::MAX {
            return Err("no active console session".to_string());
        }

        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) == 0 {
            return Err(format!(
                "OpenProcessToken: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut duplicated: HANDLE = null_mut();
        if DuplicateTokenEx(
            token,
            TOKEN_ALL_ACCESS,
            null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut duplicated,
        ) == 0
        {
            CloseHandle(token);
            return Err(format!(
                "DuplicateTokenEx: {}",
                std::io::Error::last_os_error()
            ));
        }
        let session_id = session;
        if SetTokenInformation(
            duplicated,
            TokenSessionId,
            &session_id as *const u32 as *const c_void,
            size_of::<u32>() as u32,
        ) == 0
        {
            CloseHandle(duplicated);
            CloseHandle(token);
            return Err(format!(
                "SetTokenInformation(TokenSessionId): {}",
                std::io::Error::last_os_error()
            ));
        }

        let exe = std::env::current_exe()
            .map_err(|err| format!("current_exe: {err}"))?
            .display()
            .to_string();
        let mut command = format!(
            "\"{exe}\" --probe --out \"{}\" --desktop {desktop} --watch {watch}",
            out.display()
        );
        if inject {
            command.push_str(" --inject");
        }
        let mut command: Vec<u16> = std::ffi::OsStr::new(&command)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let desktops: &[&str] = if desktop == "winlogon" {
            &["winsta0\\winlogon"]
        } else {
            &["winsta0\\default", "winsta0\\winlogon"]
        };
        for desktop in desktops {
            let desktop = wide(desktop);
            let mut startup: STARTUPINFOW = zeroed();
            startup.cb = size_of::<STARTUPINFOW>() as u32;
            startup.lpDesktop = desktop.as_ptr() as *mut u16;
            let mut process: PROCESS_INFORMATION = zeroed();
            let created = CreateProcessAsUserW(
                duplicated,
                null(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
                null(),
                null(),
                &startup,
                &mut process,
            );
            if created != 0 {
                let pid = process.dwProcessId;
                CloseHandle(process.hThread);
                CloseHandle(process.hProcess);
                CloseHandle(duplicated);
                CloseHandle(token);
                return Ok(pid);
            }
            log(
                out,
                format!(
                    "CreateProcessAsUser on '{}' failed: {}",
                    String::from_utf16_lossy(
                        &desktop[..desktop.len().saturating_sub(1)]
                    ),
                    std::io::Error::last_os_error()
                ),
            );
        }

        CloseHandle(duplicated);
        CloseHandle(token);
        Err("CreateProcessAsUser failed on every desktop".to_string())
    }
}

unsafe fn enable_privilege(name: &str) {
    let mut token: HANDLE = null_mut();
    if OpenProcessToken(
        GetCurrentProcess(),
        TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
        &mut token,
    ) == 0
    {
        return;
    }
    let name = wide(name);
    let mut luid: LUID = zeroed();
    if LookupPrivilegeValueW(null(), name.as_ptr(), &mut luid) == 0 {
        CloseHandle(token);
        return;
    }
    let mut privileges: TOKEN_PRIVILEGES = zeroed();
    privileges.PrivilegeCount = 1;
    privileges.Privileges[0] = LUID_AND_ATTRIBUTES {
        Luid: luid,
        Attributes: SE_PRIVILEGE_ENABLED,
    };
    AdjustTokenPrivileges(token, 0, &privileges, 0, null_mut(), null_mut());
    CloseHandle(token);
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn current_session() -> u32 {
    // The process id is stable and available in both service and session.
    unsafe {
        let mut session = 0u32;
        let ok = ProcessIdToSessionId(GetCurrentProcessId(), &mut session);
        if ok != 0 {
            session
        } else {
            u32::MAX
        }
    }
}

fn log(out: &Path, message: impl AsRef<str>) {
    let _ = fs::create_dir_all(out);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or(0);
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(out.join("probe.log"))
    {
        let _ = writeln!(file, "{stamp} {}", message.as_ref());
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
