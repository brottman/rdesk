//! Linux screen capture, monitor enumeration, and hardware H.264.
//!
//! KDE Plasma uses KWin's `org.kde.KWin.ScreenShot2` D-Bus API; GNOME uses the
//! Shell screenshot D-Bus service; wlroots compositors use `grim`; X11 sessions
//! use `XGetImage`/RandR and work without a compositor-specific tool. Hardware
//! H.264 is streamed through FFmpeg's NVENC/VAAPI/QSV/V4L2 encoders when one is
//! available, with full-frame JPEG as the universal fallback.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fast_image_resize::images::{Image as FirImage, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use jpeg_encoder::{ColorType, Encoder};
use serde::Deserialize;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{Fd, OwnedValue, Value};

use crate::capture::{LiveSettings, Monitor};
use crate::protocol::{CaptureSettings, Frame};
use crate::video_linux::{EncodedFrame, H264Config, LinuxH264Encoder};

pub fn enable_dpi_awareness() {}

pub fn monitor_by_name(name: &str) -> Option<Monitor> {
    list_monitors_fresh()
        .ok()?
        .into_iter()
        .find(|monitor| monitor.name == name)
}

const MONITOR_CACHE_TTL: Duration = Duration::from_secs(10);
type MonitorCache = Mutex<Option<(Instant, Vec<Monitor>)>>;
static MONITOR_CACHE: OnceLock<MonitorCache> = OnceLock::new();

fn monitor_cache() -> &'static MonitorCache {
    MONITOR_CACHE.get_or_init(|| Mutex::new(None))
}

/// Enumerates displays at most once per cache window. Calling kscreen-doctor,
/// wlr-randr, or xrandr spawns processes, so capture loops and status polls
/// share one cached result instead of re-querying every couple of seconds.
pub fn list_monitors() -> Result<Vec<Monitor>, String> {
    let cache = monitor_cache();
    let mut guard = cache
        .lock()
        .map_err(|_| "monitor cache lock poisoned".to_string())?;
    if let Some((at, monitors)) = guard.as_ref() {
        if at.elapsed() < MONITOR_CACHE_TTL {
            return Ok(monitors.clone());
        }
    }
    let monitors = enumerate_monitors()?;
    *guard = Some((Instant::now(), monitors.clone()));
    Ok(monitors)
}

/// Bypasses the cache for explicit user actions such as selecting a display.
pub fn list_monitors_fresh() -> Result<Vec<Monitor>, String> {
    let cache = monitor_cache();
    let mut guard = cache
        .lock()
        .map_err(|_| "monitor cache lock poisoned".to_string())?;
    let monitors = enumerate_monitors()?;
    *guard = Some((Instant::now(), monitors.clone()));
    Ok(monitors)
}

/// Enumerates displays. KDE's `kscreen-doctor` reports the physical mode size
/// and layout; wlroots reports the same through `wlr-randr`; X11 sessions use
/// `xrandr` or RandR via X11; a headless session gets one synthetic display so
/// the viewer can still boot.
fn enumerate_monitors() -> Result<Vec<Monitor>, String> {
    if let Ok(output) = Command::new("kscreen-doctor").arg("-j").output() {
        if output.status.success() {
            if let Ok(mut monitors) = parse_kscreen(&output.stdout) {
                if !monitors.is_empty() {
                    normalize_indices(&mut monitors);
                    return Ok(monitors);
                }
            }
        }
    }

    if let Ok(output) = Command::new("wlr-randr").arg("--json").output() {
        if output.status.success() {
            if let Ok(mut monitors) = parse_wlr_randr(&output.stdout) {
                if !monitors.is_empty() {
                    normalize_indices(&mut monitors);
                    return Ok(monitors);
                }
            }
        }
    }

    if let Ok(output) = Command::new("xrandr").arg("--query").output() {
        if output.status.success() {
            if let Ok(mut monitors) = parse_xrandr(&String::from_utf8_lossy(&output.stdout)) {
                if !monitors.is_empty() {
                    normalize_indices(&mut monitors);
                    return Ok(monitors);
                }
            }
        }
    }

    if std::env::var("DISPLAY").is_ok() && std::env::var("WAYLAND_DISPLAY").is_err() {
        if let Ok(mut monitors) = list_x11_monitors() {
            if !monitors.is_empty() {
                normalize_indices(&mut monitors);
                return Ok(monitors);
            }
        }
    }

    Ok(vec![Monitor {
        index: 0,
        name: "screen".to_string(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        primary: true,
        scale: 1.0,
    }])
}

fn normalize_indices(monitors: &mut [Monitor]) {
    for (index, monitor) in monitors.iter_mut().enumerate() {
        monitor.index = index;
    }
    if !monitors.iter().any(|monitor| monitor.primary) {
        if let Some(first) = monitors.first_mut() {
            first.primary = true;
        }
    }
}

#[derive(Debug, Deserialize)]
struct KScreenRoot {
    outputs: Vec<KScreenOutput>,
}

#[derive(Debug, Deserialize)]
struct KScreenOutput {
    name: String,
    #[serde(default)]
    connected: bool,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    priority: i32,
    #[serde(default)]
    pos: KScreenPoint,
    #[serde(default)]
    size: KScreenSize,
}

#[derive(Debug, Default, Deserialize)]
struct KScreenPoint {
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
}

#[derive(Debug, Default, Deserialize)]
struct KScreenSize {
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

fn parse_kscreen(bytes: &[u8]) -> Result<Vec<Monitor>, String> {
    let root: KScreenRoot =
        serde_json::from_slice(bytes).map_err(|err| format!("kscreen JSON: {err}"))?;
    let mut monitors: Vec<Monitor> = root
        .outputs
        .into_iter()
        .filter(|output| output.connected && output.enabled && output.size.width > 0)
        .map(|output| Monitor {
            index: 0,
            name: output.name,
            x: output.pos.x,
            y: output.pos.y,
            width: output.size.width,
            height: output.size.height,
            primary: output.priority == 1,
            scale: 1.0,
        })
        .collect();
    monitors.sort_by_key(|monitor| (monitor.y, monitor.x));
    Ok(monitors)
}

#[derive(Debug, Deserialize)]
struct WlrPoint {
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
}

#[derive(Debug, Deserialize)]
struct WlrMode {
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

#[derive(Debug, Deserialize)]
struct WlrOutput {
    name: String,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    position: Option<WlrPoint>,
    #[serde(default)]
    current_mode: Option<WlrMode>,
    #[serde(default)]
    modes: Vec<WlrMode>,
}

fn parse_wlr_randr(bytes: &[u8]) -> Result<Vec<Monitor>, String> {
    let outputs: Vec<WlrOutput> =
        serde_json::from_slice(bytes).map_err(|err| format!("wlr-randr JSON: {err}"))?;
    let mut monitors: Vec<Monitor> = outputs
        .into_iter()
        .filter(|output| output.enabled)
        .filter_map(|output| {
            let mode = output.current_mode.or_else(|| output.modes.into_iter().next())?;
            if mode.width == 0 || mode.height == 0 {
                return None;
            }
            let position = output.position.unwrap_or(WlrPoint { x: 0, y: 0 });
            Some(Monitor {
                index: 0,
                name: output.name,
                x: position.x,
                y: position.y,
                width: mode.width,
                height: mode.height,
                primary: false,
                scale: 1.0,
            })
        })
        .collect();
    monitors.sort_by_key(|monitor| (monitor.y, monitor.x));
    Ok(monitors)
}

fn parse_xrandr(text: &str) -> Result<Vec<Monitor>, String> {
    let mut monitors = Vec::new();
    for line in text.lines() {
        if !line.contains(" connected") {
            continue;
        }
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { continue };
        let primary = line.contains(" primary ");
        let Some((width, height, x, y)) = words.find_map(parse_geometry) else {
            continue;
        };
        monitors.push(Monitor {
            index: 0,
            name: name.to_string(),
            x,
            y,
            width,
            height,
            primary,
            scale: 1.0,
        });
    }
    monitors.sort_by_key(|monitor| (monitor.y, monitor.x));
    Ok(monitors)
}

fn parse_geometry(token: &str) -> Option<(u32, u32, i32, i32)> {
    let (width, rest) = token.split_once('x')?;
    let width: u32 = width.parse().ok()?;
    let (height, rest) = rest.split_once('+')?;
    let height: u32 = height.parse().ok()?;
    let (x, y) = rest.split_once('+')?;
    Some((width, height, x.parse().ok()?, y.parse().ok()?))
}

#[derive(Debug, Clone, Copy)]
enum BackendKind {
    KWin,
    Gnome,
    Grim,
    X11,
}

fn binary_in_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(name);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

fn detect_backend() -> Result<(BackendKind, &'static str), String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let session = std::env::var("XDG_SESSION_TYPE")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let wayland = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .is_some_and(|value| !value.is_empty());
    let display = std::env::var("DISPLAY")
        .ok()
        .is_some_and(|value| !value.is_empty());

    if desktop.contains("kde") || std::env::var("KDE_FULL_SESSION").is_ok() {
        return Ok((BackendKind::KWin, "KDE ScreenShot2"));
    }
    if desktop.contains("gnome") || desktop.contains("unity") || desktop.contains("pantheon") {
        return Ok((BackendKind::Gnome, "GNOME Shell Screenshot"));
    }
    if wayland && binary_in_path("grim") {
        return Ok((BackendKind::Grim, "wlroots grim"));
    }
    if session == "x11" || (!wayland && display) {
        return Ok((BackendKind::X11, "X11 RandR/XGetImage"));
    }
    if wayland {
        if desktop.contains("sway") || desktop.contains("hyprland") || desktop.contains("wlroots")
        {
            return Err(
                "This Wayland compositor needs `grim` for screen capture; install grim and retry"
                    .to_string(),
            );
        }
        return Err(
            "Unsupported Wayland compositor. rDesk supports KDE Plasma, GNOME, wlroots (grim), and X11."
                .to_string(),
        );
    }
    if display {
        return Ok((BackendKind::X11, "X11 RandR/XGetImage"));
    }
    Err("No graphical session was detected (DISPLAY and WAYLAND_DISPLAY are both unset)".to_string())
}

/// A captured raw image and the metadata KWin or a fallback returned for it.
struct RawFrame {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
}

impl RawFrame {
    fn bgra(bytes: Vec<u8>, width: u32, height: u32) -> Self {
        Self {
            bytes,
            width,
            height,
            stride: width * 4,
            format: 6,
        }
    }
}

struct KWinGrabber {
    connection: Connection,
    file: File,
    buffer: Vec<u8>,
}

impl KWinGrabber {
    fn new() -> Result<Self, String> {
        let connection = Connection::session()
            .map_err(|err| format!("could not connect to the session bus: {err}"))?;
        let fd = unsafe { libc::memfd_create(c"rdesk-frame".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!(
                "could not create the capture buffer: {}",
                std::io::Error::last_os_error()
            ));
        }
        let file = unsafe { File::from_raw_fd(fd) };
        Ok(Self {
            connection,
            file,
            buffer: Vec::new(),
        })
    }

    fn grab(&mut self, monitor: &Monitor) -> Result<RawFrame, String> {
        let proxy = Proxy::new(
            &self.connection,
            "org.kde.KWin",
            "/org/kde/KWin/ScreenShot2",
            "org.kde.KWin.ScreenShot2",
        )
        .map_err(|err| format!("could not reach KDE screen capture: {err}"))?;

        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|err| format!("could not rewind the capture buffer: {err}"))?;

        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("include-cursor", Value::Bool(true));
        options.insert("native-resolution", Value::Bool(true));

        let borrowed = unsafe { BorrowedFd::borrow_raw(self.file.as_raw_fd()) };
        let screen = monitor.name.as_str();
        let reply: HashMap<String, OwnedValue> = if screen.is_empty() || screen == "screen" {
            proxy
                .call("CaptureActiveScreen", &(options, Fd::from(borrowed)))
                .map_err(|err| format!("KDE screen capture failed: {err}"))?
        } else {
            proxy
                .call("CaptureScreen", &(screen, options, Fd::from(borrowed)))
                .map_err(|err| format!("KDE screen capture failed for {screen}: {err}"))?
        };

        let width = field_u32(&reply, "width")?;
        let height = field_u32(&reply, "height")?;
        let stride = field_u32(&reply, "stride")?;
        let format = field_u32(&reply, "format")?;
        if width == 0 || height == 0 || stride < width {
            return Err(format!(
                "KDE returned an invalid frame size ({width}x{height}, stride {stride})"
            ));
        }
        let bytes = (stride as usize)
            .checked_mul(height as usize)
            .filter(|size| *size <= 256 * 1024 * 1024)
            .ok_or_else(|| "KDE returned an oversized frame".to_string())?;

        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|err| format!("could not rewind the capture buffer: {err}"))?;
        self.buffer.resize(bytes, 0);
        self.file
            .read_exact(&mut self.buffer)
            .map_err(|err| format!("could not read the captured frame: {err}"))?;

        Ok(RawFrame {
            bytes: std::mem::take(&mut self.buffer),
            width,
            height,
            stride,
            format,
        })
    }
}

struct GnomeGrabber {
    connection: Connection,
    sequence: u64,
}

impl GnomeGrabber {
    fn new() -> Result<Self, String> {
        let connection = Connection::session()
            .map_err(|err| format!("could not connect to the session bus: {err}"))?;
        Ok(Self {
            connection,
            sequence: 0,
        })
    }

    fn grab(&mut self, monitor: &Monitor) -> Result<RawFrame, String> {
        self.sequence = self.sequence.wrapping_add(1);
        let path: PathBuf = std::env::temp_dir().join(format!(
            "rdesk-gnome-shot-{}-{}.png",
            std::process::id(),
            self.sequence
        ));
        let proxy = Proxy::new(
            &self.connection,
            "org.gnome.Shell.Screenshot",
            "/org/gnome/Shell/Screenshot",
            "org.gnome.Shell.Screenshot",
        )
        .map_err(|err| format!("could not reach GNOME screenshot service: {err}"))?;
        let filename = path.to_string_lossy().to_string();
        let result: Result<(bool, String), _> =
            proxy.call("Screenshot", &(true, false, filename.as_str()));
        let reply = match result {
            Ok(reply) => reply,
            Err(err) => {
                let _ = std::fs::remove_file(&path);
                return Err(format!("GNOME screenshot failed: {err}"));
            }
        };
        if !reply.0 {
            let _ = std::fs::remove_file(&path);
            return Err("GNOME Shell declined the screenshot request".to_string());
        }
        let used = if reply.1.trim().is_empty() {
            path.clone()
        } else {
            PathBuf::from(&reply.1)
        };
        let bytes = std::fs::read(&used)
            .map_err(|err| format!("could not read GNOME screenshot: {err}"));
        let _ = std::fs::remove_file(&path);
        if used != path {
            let _ = std::fs::remove_file(&used);
        }
        let full = decode_png(&bytes?)?;
        Ok(crop_to_monitor(full, monitor))
    }
}

struct GrimGrabber;

impl GrimGrabber {
    fn new() -> Result<Self, String> {
        if !binary_in_path("grim") {
            return Err("grim is not installed".to_string());
        }
        Ok(Self)
    }

    fn grab_output(&mut self, output: Option<&str>) -> Result<RawFrame, String> {
        let mut command = Command::new("grim");
        command.args(["-t", "ppm"]);
        if let Some(name) = output {
            command.args(["-o", name]);
        }
        command.arg("-");
        let result = command.output();
        let label = output.unwrap_or("all outputs");
        let output = result.map_err(|err| format!("could not run grim: {err}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "grim capture failed for {label}: {}",
                stderr.trim()
            ));
        }
        decode_ppm(&output.stdout)
    }

    fn grab(&mut self, monitor: &Monitor) -> Result<RawFrame, String> {
        let name = if monitor.name != "screen" && !monitor.name.is_empty() {
            Some(monitor.name.as_str())
        } else {
            None
        };
        let raw = self.grab_output(name)?;
        Ok(crop_to_monitor(raw, monitor))
    }

    fn grab_desktop(&mut self) -> Result<RawFrame, String> {
        self.grab_output(None)
    }
}

struct X11Grabber {
    connection: x11rb::rust_connection::RustConnection,
    root: x11rb::protocol::xproto::Window,
}

impl X11Grabber {
    fn new() -> Result<Self, String> {
        use x11rb::connection::Connection;
        let (connection, screen_num) =
            x11rb::connect(None).map_err(|err| format!("could not connect to X11: {err}"))?;
        let root = connection.setup().roots[screen_num].root;
        Ok(Self { connection, root })
    }

    fn grab(&mut self, monitor: &Monitor) -> Result<RawFrame, String> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};

        let (screen_w, screen_h) = {
            let screen = &self.connection.setup().roots[0];
            (screen.width_in_pixels, screen.height_in_pixels)
        };
        let (x, y, width, height) = if monitor.name == "screen" || monitor.name.is_empty() {
            (0i16, 0i16, screen_w, screen_h)
        } else {
            let x = monitor.x.clamp(0, i32::from(screen_w.saturating_sub(1))) as u16;
            let y = monitor.y.clamp(0, i32::from(screen_h.saturating_sub(1))) as u16;
            let width = monitor.width.min(u32::from(screen_w.saturating_sub(x))) as u16;
            let height = monitor.height.min(u32::from(screen_h.saturating_sub(y))) as u16;
            (x as i16, y as i16, width.max(1), height.max(1))
        };
        if width == 0 || height == 0 {
            return Err("X11 display has an empty size".to_string());
        }
        let reply = self
            .connection
            .get_image(ImageFormat::Z_PIXMAP, self.root, x, y, width, height, u32::MAX)
            .map_err(|err| format!("X11 GetImage failed: {err}"))?
            .reply()
            .map_err(|err| format!("X11 GetImage reply failed: {err}"))?;

        let depth = reply.depth;
        let format = self
            .connection
            .setup()
            .pixmap_formats
            .iter()
            .find(|format| format.depth == depth)
            .cloned();
        let bits_per_pixel = format
            .as_ref()
            .map(|format| format.bits_per_pixel as usize)
            .unwrap_or(if depth > 16 { 32 } else { 16 });
        let scanline_pad = format
            .as_ref()
            .map(|format| format.scanline_pad as usize)
            .unwrap_or(32)
            .max(8);
        let bytes_per_pixel = bits_per_pixel.div_ceil(8);
        let row_bits = width as usize * bits_per_pixel;
        let stride = (row_bits.div_ceil(scanline_pad) * scanline_pad) / 8;
        let needed = stride
            .checked_mul(height as usize)
            .ok_or_else(|| "X11 image size overflowed".to_string())?;
        if reply.data.len() < needed {
            return Err("X11 returned a truncated image".to_string());
        }
        let lsb = matches!(
            self.connection.setup().image_byte_order,
            x11rb::protocol::xproto::ImageOrder::LSB_FIRST
        );

        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        for row in 0..height as usize {
            let source_row = row * stride;
            let target_row = row * width as usize * 4;
            for col in 0..width as usize {
                let p = source_row + col * bytes_per_pixel;
                let q = target_row + col * 4;
                match bits_per_pixel {
                    32 => {
                        let (b, g, r, a) = if lsb {
                            (
                                reply.data[p],
                                reply.data[p + 1],
                                reply.data[p + 2],
                                reply.data[p + 3],
                            )
                        } else {
                            (
                                reply.data[p + 3],
                                reply.data[p + 2],
                                reply.data[p + 1],
                                reply.data[p],
                            )
                        };
                        bgra[q] = b;
                        bgra[q + 1] = g;
                        bgra[q + 2] = r;
                        bgra[q + 3] = if depth == 32 { a } else { 255 };
                    }
                    24 => {
                        let (b, g, r) = if lsb {
                            (reply.data[p], reply.data[p + 1], reply.data[p + 2])
                        } else {
                            (reply.data[p + 2], reply.data[p + 1], reply.data[p])
                        };
                        bgra[q] = b;
                        bgra[q + 1] = g;
                        bgra[q + 2] = r;
                        bgra[q + 3] = 255;
                    }
                    16 => {
                        let value = if lsb {
                            u16::from_le_bytes([reply.data[p], reply.data[p + 1]])
                        } else {
                            u16::from_be_bytes([reply.data[p], reply.data[p + 1]])
                        };
                        let r = ((value >> 11) & 0x1f) as u8;
                        let g = ((value >> 5) & 0x3f) as u8;
                        let b = (value & 0x1f) as u8;
                        bgra[q] = (b << 3) | (b >> 2);
                        bgra[q + 1] = (g << 2) | (g >> 4);
                        bgra[q + 2] = (r << 3) | (r >> 2);
                        bgra[q + 3] = 255;
                    }
                    _ => {
                        bgra[q] = reply.data[p];
                        bgra[q + 1] = reply.data[p];
                        bgra[q + 2] = reply.data[p];
                        bgra[q + 3] = 255;
                    }
                }
            }
        }
        Ok(RawFrame::bgra(bgra, u32::from(width), u32::from(height)))
    }
}

fn list_x11_monitors() -> Result<Vec<Monitor>, String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as RandrExt;
    use x11rb::protocol::xproto::ConnectionExt as XprotoExt;

    let (connection, screen_num) =
        x11rb::connect(None).map_err(|err| format!("could not connect to X11: {err}"))?;
    let root = connection.setup().roots[screen_num].root;
    if let Ok(cookie) = connection.randr_get_monitors(root, true) {
        if let Ok(reply) = cookie.reply() {
            let mut monitors = Vec::new();
            for (index, monitor) in reply.monitors.into_iter().enumerate() {
                if monitor.width == 0 || monitor.height == 0 {
                    continue;
                }
                let name = connection
                    .get_atom_name(monitor.name)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .map(|reply| String::from_utf8_lossy(&reply.name).to_string())
                    .unwrap_or_else(|| format!("X11-{index}"));
                monitors.push(Monitor {
                    index,
                    name,
                    x: i32::from(monitor.x),
                    y: i32::from(monitor.y),
                    width: u32::from(monitor.width),
                    height: u32::from(monitor.height),
                    primary: monitor.primary,
                    scale: 1.0,
                });
            }
            if !monitors.is_empty() {
                return Ok(monitors);
            }
        }
    }
    let screen = &connection.setup().roots[screen_num];
    Ok(vec![Monitor {
        index: 0,
        name: "screen".to_string(),
        x: 0,
        y: 0,
        width: u32::from(screen.width_in_pixels),
        height: u32::from(screen.height_in_pixels),
        primary: true,
        scale: 1.0,
    }])
}

enum ScreenGrabber {
    KWin(KWinGrabber),
    Gnome(GnomeGrabber),
    Grim(GrimGrabber),
    X11(X11Grabber),
}

impl ScreenGrabber {
    fn create(kind: BackendKind) -> Result<Self, String> {
        match kind {
            BackendKind::KWin => KWinGrabber::new().map(Self::KWin),
            BackendKind::Gnome => GnomeGrabber::new().map(Self::Gnome),
            BackendKind::Grim => GrimGrabber::new().map(Self::Grim),
            BackendKind::X11 => X11Grabber::new().map(Self::X11),
        }
    }

    fn grab(&mut self, monitor: &Monitor) -> Result<RawFrame, String> {
        match self {
            Self::KWin(grabber) => grabber.grab(monitor),
            Self::Gnome(grabber) => grabber.grab(monitor),
            Self::Grim(grabber) => grabber.grab(monitor),
            Self::X11(grabber) => grabber.grab(monitor),
        }
    }

    /// Grabs every display in one call when the backend supports it, so the
    /// all-displays view does not take one full screenshot per monitor.
    fn grab_desktop(&mut self) -> Result<Option<RawFrame>, String> {
        match self {
            // KWin's ScreenShot2 API exposes per-screen calls here.
            Self::KWin(_) => Ok(None),
            Self::Gnome(grabber) => {
                let monitor = Monitor {
                    index: 0,
                    name: "screen".to_string(),
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    primary: true,
                    scale: 1.0,
                };
                grabber.grab(&monitor).map(Some)
            }
            Self::Grim(grabber) => grabber.grab_desktop().map(Some),
            Self::X11(grabber) => {
                let monitor = Monitor {
                    index: 0,
                    name: "screen".to_string(),
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    primary: true,
                    scale: 1.0,
                };
                grabber.grab(&monitor).map(Some)
            }
        }
    }
}

fn decode_png(bytes: &[u8]) -> Result<RawFrame, String> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|err| format!("could not decode the PNG screenshot: {err}"))?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut bgra = Vec::with_capacity(rgba.len());
    for pixel in rgba.pixels() {
        let [r, g, b, a] = pixel.0;
        bgra.extend_from_slice(&[b, g, r, a]);
    }
    Ok(RawFrame::bgra(bgra, width, height))
}

fn decode_ppm(bytes: &[u8]) -> Result<RawFrame, String> {
    fn token<'a>(bytes: &'a [u8], position: &mut usize) -> Option<&'a [u8]> {
        loop {
            while *position < bytes.len() && bytes[*position].is_ascii_whitespace() {
                *position += 1;
            }
            if *position < bytes.len() && bytes[*position] == b'#' {
                while *position < bytes.len() && bytes[*position] != b'\n' {
                    *position += 1;
                }
                continue;
            }
            break;
        }
        let start = *position;
        while *position < bytes.len() && !bytes[*position].is_ascii_whitespace() {
            *position += 1;
        }
        (*position > start).then_some(&bytes[start..*position])
    }

    let mut position = 0usize;
    let magic = token(bytes, &mut position).ok_or_else(|| "PPM is empty".to_string())?;
    if magic != b"P6" {
        return Err("PPM screenshot is not binary RGB (P6)".to_string());
    }
    let width: u32 = std::str::from_utf8(token(bytes, &mut position).unwrap_or(b""))
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| "PPM width is invalid".to_string())?;
    let height: u32 = std::str::from_utf8(token(bytes, &mut position).unwrap_or(b""))
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| "PPM height is invalid".to_string())?;
    let max: u32 = std::str::from_utf8(token(bytes, &mut position).unwrap_or(b""))
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| "PPM max value is invalid".to_string())?;
    if max != 255 || width == 0 || height == 0 {
        return Err("PPM screenshot has an unsupported format".to_string());
    }
    // PPM has a single whitespace byte between the max value and the pixels.
    if position < bytes.len() && bytes[position].is_ascii_whitespace() {
        if bytes[position] == b'\r' && bytes.get(position + 1) == Some(&b'\n') {
            position += 2;
        } else {
            position += 1;
        }
    }
    let pixels = bytes
        .get(position..)
        .ok_or_else(|| "PPM pixel data is missing".to_string())?;
    let expected = width as usize * height as usize * 3;
    if pixels.len() < expected {
        return Err("PPM pixel data is truncated".to_string());
    }
    let mut bgra = Vec::with_capacity(width as usize * height as usize * 4);
    for pixel in pixels[..expected].chunks_exact(3) {
        bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
    }
    Ok(RawFrame::bgra(bgra, width, height))
}

fn crop_to_monitor(raw: RawFrame, monitor: &Monitor) -> RawFrame {
    if monitor.name == "screen"
        || monitor.name.is_empty()
        || (raw.width == monitor.width && raw.height == monitor.height)
    {
        return raw;
    }
    let x = monitor.x.max(0) as u32;
    let y = monitor.y.max(0) as u32;
    let width = monitor.width.min(raw.width.saturating_sub(x));
    let height = monitor.height.min(raw.height.saturating_sub(y));
    if width == 0 || height == 0 || (x == 0 && y == 0 && width == raw.width && height == raw.height)
    {
        return raw;
    }
    let source_stride = raw.stride as usize;
    let row_bytes = width as usize * 4;
    let mut bytes = vec![0u8; row_bytes * height as usize];
    for row in 0..height as usize {
        let source = (y as usize + row) * source_stride + x as usize * 4;
        let target = row * row_bytes;
        if source + row_bytes <= raw.bytes.len() {
            bytes[target..target + row_bytes]
                .copy_from_slice(&raw.bytes[source..source + row_bytes]);
        }
    }
    let format = if raw.format == 4 || raw.format == 5 || raw.format == 6 {
        raw.format
    } else {
        6
    };
    RawFrame {
        bytes,
        width,
        height,
        stride: width * 4,
        format,
    }
}

fn field_u32(reply: &HashMap<String, OwnedValue>, key: &str) -> Result<u32, String> {
    reply
        .get(key)
        .and_then(|value| value.downcast_ref::<u32>().ok())
        .ok_or_else(|| format!("KDE screen capture did not return {key}"))
}

type VideoTx = Option<tokio::sync::mpsc::UnboundedSender<crate::protocol::ServerMsg>>;

pub struct CaptureSession {
    frames: Option<Receiver<Frame>>,
    error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    startup_note: Option<String>,
    backend: &'static str,
}

impl CaptureSession {
    pub fn start(monitor: &Monitor, settings: Arc<LiveSettings>) -> Result<Self, String> {
        Self::start_inner(monitor, settings, None)
    }

    pub fn start_with_video(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        video_tx: VideoTx,
    ) -> Result<Self, String> {
        Self::start_inner(monitor, settings, video_tx)
    }

    pub fn start_desktop(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        video_tx: VideoTx,
    ) -> Result<Self, String> {
        Self::start_inner(monitor, settings, video_tx)
    }

    fn start_inner(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        video_tx: VideoTx,
    ) -> Result<Self, String> {
        let (kind, backend) = detect_backend()?;
        let (tx, rx) = sync_channel(1);
        let error = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_settings = settings.clone();
        let thread_error = error.clone();
        let thread_stop = stop.clone();
        let monitor = monitor.clone();
        let all = monitor.index == crate::capture::ALL_MONITORS_INDEX;
        let thread = std::thread::Builder::new()
            .name("rdesk-capture".to_string())
            .spawn(move || {
                if all {
                    capture_loop_all(
                        &monitor,
                        kind,
                        thread_settings,
                        tx,
                        thread_error,
                        thread_stop,
                        video_tx,
                    )
                } else {
                    capture_loop(
                        &monitor,
                        kind,
                        thread_settings,
                        tx,
                        thread_error,
                        thread_stop,
                        video_tx,
                    )
                }
            })
            .map_err(|err| format!("could not start the capture thread: {err}"))?;
        Ok(Self {
            frames: Some(rx),
            error,
            stop,
            thread: Some(thread),
            startup_note: None,
            backend,
        })
    }

    pub fn take_frames(&mut self) -> Option<Receiver<Frame>> {
        self.frames.take()
    }

    pub fn error_handle(&self) -> Arc<Mutex<Option<String>>> {
        self.error.clone()
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend
    }

    pub fn startup_note(&self) -> Option<&str> {
        self.startup_note.as_deref()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn capture_loop(
    monitor: &Monitor,
    kind: BackendKind,
    settings: Arc<LiveSettings>,
    tx: SyncSender<Frame>,
    error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    video_tx: VideoTx,
) {
    let mut grabber = match ScreenGrabber::create(kind) {
        Ok(grabber) => grabber,
        Err(err) => {
            set_error(&error, err);
            return;
        }
    };
    let mut video = LinuxVideoState::new(video_tx);
    let mut jpeg = LinuxJpegState::new();
    let mut failures = 0u32;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        let raw = match grabber.grab(monitor) {
            Ok(raw) => {
                failures = 0;
                raw
            }
            Err(err) => {
                failures += 1;
                // A compositor can briefly refuse capture while switching
                // desktops, locking, or restarting. Retry a few times.
                if failures >= 3 {
                    set_error(&error, err);
                    break;
                }
                eprintln!("capture retry {failures}: {err}");
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
        };
        let capture_ms = started.elapsed().as_secs_f32() * 1000.0;

        let encoded = Instant::now();
        let settings_now = settings.get();
        match encode_frame(raw, settings_now, &tx, &settings, &mut video, &mut jpeg) {
            Ok(()) => {
                settings.set_timings(capture_ms, encoded.elapsed().as_secs_f32() * 1000.0);
            }
            Err(err) => {
                set_error(&error, err);
                break;
            }
        }

        let target = Duration::from_millis(1000 / u64::from(settings_now.fps.max(1)));
        let elapsed = started.elapsed();
        if elapsed < target {
            std::thread::sleep(target - elapsed);
        }
    }
}

/// Captures every screen and composites them into one bounding-box frame.
fn capture_loop_all(
    bounds: &Monitor,
    kind: BackendKind,
    settings: Arc<LiveSettings>,
    tx: SyncSender<Frame>,
    error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    video_tx: VideoTx,
) {
    let mut grabber = match ScreenGrabber::create(kind) {
        Ok(grabber) => grabber,
        Err(err) => {
            set_error(&error, err);
            return;
        }
    };
    let mut video = LinuxVideoState::new(video_tx);
    let mut jpeg = LinuxJpegState::new();
    let mut monitors = list_monitors().unwrap_or_default();
    let mut refreshed_at = Instant::now() - Duration::from_secs(11);
    let mut failures = 0u32;
    let mut canvas: Vec<u8> = Vec::new();
    let direct_desktop = matches!(
        kind,
        BackendKind::Gnome | BackendKind::Grim | BackendKind::X11
    );
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        if refreshed_at.elapsed() >= Duration::from_secs(10) {
            refreshed_at = Instant::now();
            if let Ok(latest) = list_monitors() {
                if !latest.is_empty() {
                    monitors = latest;
                }
            }
        }
        let width = bounds.width.max(1);
        let height = bounds.height.max(1);
        let grabbable = if direct_desktop {
            match grabber.grab_desktop() {
                Ok(Some(raw)) => {
                    if raw.width == width
                        && raw.height == height
                        && bounds.x == 0
                        && bounds.y == 0
                    {
                        Ok(raw)
                    } else {
                        // The backend returned the desktop from coordinate
                        // origin; place it into the virtual bounding box.
                        let origin = Monitor {
                            index: 0,
                            name: "screen".to_string(),
                            x: 0,
                            y: 0,
                            width: raw.width,
                            height: raw.height,
                            primary: true,
                            scale: 1.0,
                        };
                        canvas.clear();
                        canvas.resize(width as usize * height as usize * 4, 0);
                        match blit_raw(&mut canvas, width, height, bounds, &origin, &raw) {
                            Ok(()) => Ok(RawFrame {
                                bytes: std::mem::take(&mut canvas),
                                width,
                                height,
                                stride: width * 4,
                                format: 6,
                            }),
                            Err(err) => Err(err),
                        }
                    }
                }
                Ok(None) => Err("desktop capture is unavailable".to_string()),
                Err(err) => Err(err),
            }
        } else {
            canvas.clear();
            canvas.resize(width as usize * height as usize * 4, 0);
            let mut failed: Option<String> = None;
            for monitor in &monitors {
                match grabber.grab(monitor) {
                    Ok(raw) => {
                        if let Err(err) =
                            blit_raw(&mut canvas, width, height, bounds, monitor, &raw)
                        {
                            failed = Some(err);
                            break;
                        }
                    }
                    Err(err) => {
                        failed = Some(err);
                        break;
                    }
                }
            }
            match failed {
                None => Ok(RawFrame {
                    bytes: std::mem::take(&mut canvas),
                    width,
                    height,
                    stride: width * 4,
                    format: 6,
                }),
                Some(err) => Err(err),
            }
        };
        let raw = match grabbable {
            Ok(raw) => raw,
            Err(err) => {
                failures += 1;
                if failures >= 3 {
                    set_error(&error, err);
                    break;
                }
                eprintln!("capture retry {failures}: {err}");
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
        };
        failures = 0;

        let capture_ms = started.elapsed().as_secs_f32() * 1000.0;
        let encoded = Instant::now();
        let settings_now = settings.get();
        match encode_frame(raw, settings_now, &tx, &settings, &mut video, &mut jpeg) {
            Ok(()) => {
                settings.set_timings(capture_ms, encoded.elapsed().as_secs_f32() * 1000.0);
            }
            Err(err) => {
                set_error(&error, err);
                break;
            }
        }
        let target = Duration::from_millis(1000 / u64::from(settings_now.fps.max(1)));
        let elapsed = started.elapsed();
        if elapsed < target {
            std::thread::sleep(target - elapsed);
        }
    }
}

/// Copies one screen's raw pixels into the composite canvas at its virtual
/// desktop offset, converting the common KWin formats to BGRA.
fn blit_raw(
    canvas: &mut [u8],
    canvas_width: u32,
    canvas_height: u32,
    bounds: &Monitor,
    monitor: &Monitor,
    raw: &RawFrame,
) -> Result<(), String> {
    if raw.width == 0 || raw.height == 0 {
        return Ok(());
    }
    let bytes_per_pixel = match raw.format {
        4 | 5 | 6 | 16 | 17 | 18 => 4usize,
        13 => 3usize,
        other => {
            return Err(format!(
                "KDE returned unsupported image format {other}; rDesk currently supports RGB/RGBA/BGRA"
            ))
        }
    };
    let row_bytes = raw.width as usize * bytes_per_pixel;
    let stride = raw.stride as usize;
    if stride < row_bytes || raw.bytes.len() < stride * raw.height as usize {
        return Err(format!(
            "KDE returned a frame with an invalid stride ({stride} for {row_bytes}-byte rows)"
        ));
    }
    let dx = (monitor.x.saturating_sub(bounds.x)).max(0) as u32;
    let dy = (monitor.y.saturating_sub(bounds.y)).max(0) as u32;
    if dx >= canvas_width || dy >= canvas_height {
        return Ok(());
    }
    let copy_width = raw.width.min(canvas_width - dx) as usize;
    let copy_height = raw.height.min(canvas_height - dy) as usize;
    if copy_width == 0 || copy_height == 0 {
        return Ok(());
    }
    let canvas_stride = canvas_width as usize * 4;
    for row in 0..copy_height {
        let source = row * stride;
        let target = (dy as usize + row) * canvas_stride + dx as usize * 4;
        match raw.format {
            4 | 5 | 6 => {
                canvas[target..target + copy_width * 4]
                    .copy_from_slice(&raw.bytes[source..source + copy_width * 4]);
            }
            13 => {
                for column in 0..copy_width {
                    let p = source + column * 3;
                    let q = target + column * 4;
                    canvas[q] = raw.bytes[p + 2];
                    canvas[q + 1] = raw.bytes[p + 1];
                    canvas[q + 2] = raw.bytes[p];
                    canvas[q + 3] = 255;
                }
            }
            _ => {
                for column in 0..copy_width {
                    let p = source + column * 4;
                    let q = target + column * 4;
                    canvas[q] = raw.bytes[p + 2];
                    canvas[q + 1] = raw.bytes[p + 1];
                    canvas[q + 2] = raw.bytes[p];
                    canvas[q + 3] = raw.bytes[p + 3];
                }
            }
        }
    }
    Ok(())
}

fn set_error(slot: &Arc<Mutex<Option<String>>>, message: String) {
    eprintln!("capture error: {message}");
    if let Ok(mut slot) = slot.lock() {
        *slot = Some(message);
    }
}

struct LinuxVideoState {
    video_tx: VideoTx,
    encoder: Option<LinuxH264Encoder>,
    target_width: u32,
    target_height: u32,
    source_width: u32,
    source_height: u32,
    announced: bool,
    last_video_setting: bool,
    generation: u16,
    last_output_at: Instant,
    discard_until_keyframe: bool,
    restart_after_drop: bool,
}

impl LinuxVideoState {
    fn new(video_tx: VideoTx) -> Self {
        Self {
            video_tx,
            encoder: None,
            target_width: 0,
            target_height: 0,
            source_width: 0,
            source_height: 0,
            announced: false,
            last_video_setting: false,
            generation: 0,
            last_output_at: Instant::now(),
            discard_until_keyframe: false,
            restart_after_drop: false,
        }
    }

    fn send_mode(&self, enabled: bool, codec: &str, width: u32, height: u32, generation: u16) {
        if let Some(tx) = &self.video_tx {
            let _ = tx.send(crate::protocol::ServerMsg::VideoMode {
                enabled,
                codec: codec.to_string(),
                width,
                height,
                generation,
            });
        }
    }

    fn codec_for_height(height: u32) -> &'static str {
        if height > 720 {
            "avc1.42E028"
        } else {
            "avc1.42E01F"
        }
    }

    fn disable(&mut self, settings: &LiveSettings, reason: &str) {
        if self.encoder.take().is_some() {
            if !reason.is_empty() {
                settings.note(reason.to_string());
            }
            self.send_mode(false, "", 0, 0, self.generation);
        }
        self.announced = false;
        self.discard_until_keyframe = false;
        self.restart_after_drop = false;
    }

    fn encode(
        &mut self,
        bgra: &mut Vec<u8>,
        width: u32,
        height: u32,
        settings: &Arc<LiveSettings>,
        current: CaptureSettings,
        frame_tx: &SyncSender<Frame>,
    ) -> Result<bool, String> {
        if width != self.source_width || height != self.source_height {
            self.source_width = width;
            self.source_height = height;
            if self.encoder.is_some() {
                self.disable(settings, "");
            }
            self.announced = false;
        }
        let want_video = settings.video();
        if want_video != self.last_video_setting {
            self.last_video_setting = want_video;
            self.announced = false;
        }
        if !want_video && self.encoder.is_some() {
            self.disable(settings, "");
        }

        if want_video && self.encoder.is_none() && !self.announced {
            self.announced = true;
            let target_width = width.min(current.max_width as u32).max(2) & !1;
            let target_height = (((height as u64 * target_width as u64) / width.max(1) as u64)
                as u32)
                .max(2)
                & !1;
            if width > 0 && height > 0 && target_width % 2 == 0 && target_height % 2 == 0 {
                let config = H264Config::for_preset(
                    target_width,
                    target_height,
                    u32::from(current.fps),
                    current.quality,
                );
                match LinuxH264Encoder::new(config) {
                    Ok(encoder) => {
                        self.target_width = target_width;
                        self.target_height = target_height;
                        self.generation = self.generation.wrapping_add(1);
                        settings.note(format!(
                            "Linux hardware video encoder: {} ({}x{})",
                            encoder.backend_name(),
                            target_width,
                            target_height
                        ));
                        self.send_mode(
                            true,
                            Self::codec_for_height(target_height),
                            target_width,
                            target_height,
                            self.generation,
                        );
                        self.encoder = Some(encoder);
                        self.last_output_at = Instant::now();
                    }
                    Err(err) => {
                        settings.note(format!("Linux hardware H.264 unavailable: {err}"));
                        self.send_mode(false, "", 0, 0, self.generation);
                    }
                }
            } else {
                self.send_mode(false, "", 0, 0, self.generation);
            }
        }

        if self.encoder.is_none() {
            return Ok(false);
        }

        let force_key = settings.take_keyframe() || self.restart_after_drop;
        if self.restart_after_drop {
            self.discard_until_keyframe = true;
        }
        self.restart_after_drop = false;
        if force_key {
            let restart = self
                .encoder
                .as_mut()
                .map(|encoder| encoder.restart())
                .unwrap_or_else(|| Err("video encoder disappeared".to_string()));
            match restart {
                Ok(()) => {
                    self.generation = self.generation.wrapping_add(1);
                    self.send_mode(
                        true,
                        Self::codec_for_height(self.target_height),
                        self.target_width,
                        self.target_height,
                        self.generation,
                    );
                    self.last_output_at = Instant::now();
                }
                Err(err) => {
                    self.disable(
                        settings,
                        &format!("Linux video encoder restart failed: {err}"),
                    );
                    return Ok(false);
                }
            }
        }

        let target_width = self.target_width;
        let target_height = self.target_height;
        let result = if target_width == width && target_height == height {
            // Move the freshly converted capture buffer straight to the
            // encoder thread instead of copying it into another queue buffer.
            let input = std::mem::take(bgra);
            self.encoder
                .as_mut()
                .map(|encoder| encoder.encode(input, false, false))
        } else {
            match self.encoder.as_mut() {
                Some(encoder) => {
                    let options = ResizeOptions {
                        algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
                        mul_div_alpha: false,
                        ..ResizeOptions::default()
                    };
                    let mut destination_buffer =
                        encoder.input_buffer(target_width as usize * target_height as usize * 4);
                    let resized = ImageRef::new(width, height, bgra, PixelType::U8x4)
                        .map_err(|err| format!("Could not prepare the Linux video frame: {err}"))
                        .and_then(|source| {
                            let mut destination = FirImage::from_slice_u8(
                                target_width,
                                target_height,
                                &mut destination_buffer,
                                PixelType::U8x4,
                            )
                            .map_err(|err| {
                                format!("Could not size the Linux video frame: {err}")
                            })?;
                            Resizer::new()
                                .resize(&source, &mut destination, Some(&options))
                                .map_err(|err| {
                                    format!("Could not resize the Linux video frame: {err}")
                                })
                        });
                    match resized {
                        Ok(()) => Some(encoder.encode(destination_buffer, true, false)),
                        Err(err) => Some(Err(err)),
                    }
                }
                None => None,
            }
        };
        let frames = match result {
            Some(Ok(frames)) => frames,
            Some(Err(err)) => {
                self.disable(settings, &format!("Linux video encoder stopped: {err}"));
                // Drop this frame rather than fall back with a consumed buffer;
                // the next frame will switch cleanly to JPEG.
                return Ok(true);
            }
            None => return Ok(false),
        };

        if frames.is_empty() && self.last_output_at.elapsed() >= Duration::from_secs(5) {
            // An encoder can accept input forever without ever producing a
            // usable access unit. Fall back to JPEG instead of freezing the
            // viewer on its first frame.
            self.disable(
                settings,
                "Linux video encoder produced no frames; switching to JPEG",
            );
            return Ok(false);
        }
        if !frames.is_empty() {
            self.last_output_at = Instant::now();
        }
        for item in frames {
            if self.discard_until_keyframe {
                if item.keyframe {
                    self.discard_until_keyframe = false;
                } else {
                    continue;
                }
            }
            let pushed = push_video_frame(
                frame_tx,
                settings,
                item,
                self.target_width,
                self.target_height,
                width,
                height,
                self.generation,
            );
            if !pushed {
                settings.note_video_drop();
                self.restart_after_drop = true;
                self.discard_until_keyframe = true;
            }
        }
        if let Some(encoder) = self.encoder.as_ref() {
            settings.set_video_pts_regressions(encoder.pts_regressions());
            let (inputs, refused) = encoder.input_stats();
            settings.set_video_input_stats(inputs, refused);
        }
        Ok(true)
    }
}

fn push_video_frame(
    frame_tx: &SyncSender<Frame>,
    settings: &LiveSettings,
    item: EncodedFrame,
    width: u32,
    height: u32,
    screen_width: u32,
    screen_height: u32,
    generation: u16,
) -> bool {
    settings.note_video_frame(
        item.keyframe,
        item.idr,
        item.data.len(),
        item.nals,
        item.slices,
    );
    frame_tx
        .try_send(Frame {
            jpeg: item.data,
            regions: Vec::new(),
            width,
            height,
            x: 0,
            y: 0,
            screen_width,
            screen_height,
            partial: false,
            video: true,
            keyframe: item.keyframe,
            pts_ms: item.pts_ms,
            video_generation: generation,
        })
        .is_ok()
}

fn raw_to_bgra(raw: RawFrame) -> Result<(Vec<u8>, u32, u32), String> {
    let width = raw.width;
    let height = raw.height;
    if width == 0 || height == 0 {
        return Err("capture returned an empty frame".to_string());
    }
    let stride = raw.stride as usize;
    let (bytes_per_pixel, kind) = match raw.format {
        4 | 5 | 6 => (4usize, 0u8),
        13 => (3usize, 1u8),
        16 | 17 | 18 => (4usize, 2u8),
        other => {
            return Err(format!(
                "capture returned unsupported image format {other}; rDesk currently supports RGB/RGBA/BGRA"
            ))
        }
    };
    let row_bytes = width as usize * bytes_per_pixel;
    if stride < row_bytes || raw.bytes.len() < stride * height as usize {
        return Err(format!(
            "capture returned a frame with an invalid stride ({stride} for {row_bytes}-byte rows)"
        ));
    }
    let expected = width as usize * height as usize * 4;
    if kind == 0 && stride == row_bytes && raw.bytes.len() >= expected {
        let mut bytes = raw.bytes;
        bytes.truncate(expected);
        return Ok((bytes, width, height));
    }
    let mut bgra = vec![0u8; expected];
    for row in 0..height as usize {
        let source = row * stride;
        let target = row * width as usize * 4;
        match kind {
            0 => {
                bgra[target..target + width as usize * 4]
                    .copy_from_slice(&raw.bytes[source..source + width as usize * 4]);
            }
            1 => {
                for column in 0..width as usize {
                    let p = source + column * 3;
                    let q = target + column * 4;
                    bgra[q] = raw.bytes[p + 2];
                    bgra[q + 1] = raw.bytes[p + 1];
                    bgra[q + 2] = raw.bytes[p];
                    bgra[q + 3] = 255;
                }
            }
            _ => {
                for column in 0..width as usize {
                    let p = source + column * 4;
                    let q = target + column * 4;
                    bgra[q] = raw.bytes[p + 2];
                    bgra[q + 1] = raw.bytes[p + 1];
                    bgra[q + 2] = raw.bytes[p];
                    bgra[q + 3] = raw.bytes[p + 3];
                }
            }
        }
    }
    Ok((bgra, width, height))
}

struct LinuxJpegState {
    last: Vec<u8>,
    full: Option<(u32, u32, u32)>,
    frames_since_full: u32,
    last_full_at: Instant,
    crop_scratch: Vec<u8>,
    resize_image: Option<FirImage<'static>>,
}

impl LinuxJpegState {
    fn new() -> Self {
        Self {
            last: Vec::new(),
            full: None,
            frames_since_full: 0,
            last_full_at: Instant::now() - Duration::from_secs(10),
            crop_scratch: Vec::new(),
            resize_image: None,
        }
    }

    fn invalidate(&mut self) {
        self.last.clear();
        self.full = None;
        self.frames_since_full = 0;
    }
}

fn resize_image<'a>(
    slot: &'a mut Option<FirImage<'static>>,
    width: u32,
    height: u32,
) -> &'a mut FirImage<'static> {
    let replace = match slot.as_ref() {
        Some(image) => image.width() != width || image.height() != height,
        None => true,
    };
    if replace {
        *slot = Some(FirImage::new(width, height, PixelType::U8x4));
    }
    slot.as_mut().expect("resize image was just created")
}

/// Bounding box of pixels that differ from the previous Linux JPEG frame.
/// Unchanged frames are skipped so an idle host does not re-encode and resend
/// the whole screen.
fn changed_bbox(
    previous: &[u8],
    current: &[u8],
    width: u32,
    height: u32,
) -> Option<(u32, u32, u32, u32)> {
    if width == 0 || height == 0 || previous.len() != current.len() {
        return None;
    }
    let stride = width as usize * 4;
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..height as usize {
        let start = y * stride;
        let before = &previous[start..start + stride];
        let after = &current[start..start + stride];
        if before == after {
            continue;
        }
        let mut first = 0usize;
        while first < stride && before[first] == after[first] {
            first += 1;
        }
        let mut last = stride;
        while last > first && before[last - 1] == after[last - 1] {
            last -= 1;
        }
        let left = (first / 4) as u32;
        let right = last.div_ceil(4) as u32;
        min_x = min_x.min(left);
        max_x = max_x.max(right);
        min_y = min_y.min(y as u32);
        max_y = max_y.max(y as u32 + 1);
    }
    if max_x <= min_x || max_y <= min_y {
        None
    } else {
        Some((min_x, min_y, max_x - min_x, max_y - min_y))
    }
}

fn encode_full_jpeg(
    pixels: &[u8],
    width: u32,
    height: u32,
    target_width: u32,
    target_height: u32,
    settings: CaptureSettings,
    resize_slot: &mut Option<FirImage<'static>>,
) -> Result<Vec<u8>, String> {
    let mut jpeg = Vec::new();
    if target_width == width && target_height == height {
        Encoder::new(&mut jpeg, settings.quality)
            .encode(pixels, width as u16, height as u16, ColorType::Bgra)
            .map_err(|err| format!("JPEG encode failed: {err}"))?;
    } else {
        let source = ImageRef::new(width, height, pixels, PixelType::U8x4)
            .map_err(|err| format!("could not prepare the frame for resizing: {err}"))?;
        let destination = resize_image(resize_slot, target_width, target_height);
        let options = ResizeOptions {
            algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
            mul_div_alpha: false,
            ..ResizeOptions::default()
        };
        Resizer::new()
            .resize(&source, destination, Some(&options))
            .map_err(|err| format!("could not resize the frame: {err}"))?;
        Encoder::new(&mut jpeg, settings.quality)
            .encode(
                destination.buffer(),
                target_width as u16,
                target_height as u16,
                ColorType::Bgra,
            )
            .map_err(|err| format!("JPEG encode failed: {err}"))?;
    }
    Ok(jpeg)
}

fn encode_region(
    data: &[u8],
    screen_width: u32,
    screen_height: u32,
    rect: (u32, u32, u32, u32),
    settings: CaptureSettings,
    scratch: &mut Vec<u8>,
    resize_slot: &mut Option<FirImage<'static>>,
) -> Result<Option<crate::protocol::FrameRegion>, String> {
    let (x, y, w, h) = rect;
    let x2 = (x + w).min(screen_width);
    let y2 = (y + h).min(screen_height);
    if screen_width == 0 || screen_height == 0 || x >= x2 || y >= y2 {
        return Ok(None);
    }

    let target_screen_width = screen_width.min(settings.max_width as u32).max(1);
    let target_screen_height =
        ((screen_height as u64 * target_screen_width as u64) / screen_width as u64).max(1) as u32;
    let scale_x = target_screen_width as f64 / screen_width as f64;
    let scale_y = target_screen_height as f64 / screen_height as f64;
    let dx = (x as f64 * scale_x).round() as u32;
    let dx2 = (x2 as f64 * scale_x).round() as u32;
    let dy = (y as f64 * scale_y).round() as u32;
    let dy2 = (y2 as f64 * scale_y).round() as u32;
    let target_width = (dx2 - dx).max(1);
    let target_height = (dy2 - dy).max(1);

    let crop_width = x2 - x;
    let crop_height = y2 - y;
    let row_bytes = crop_width as usize * 4;
    let stride = screen_width as usize * 4;
    scratch.clear();
    scratch.resize(row_bytes * crop_height as usize, 0);
    for row in 0..crop_height as usize {
        let start = (y as usize + row) * stride + x as usize * 4;
        let target = row * row_bytes;
        scratch[target..target + row_bytes].copy_from_slice(&data[start..start + row_bytes]);
    }

    let mut jpeg = Vec::new();
    if target_width == crop_width && target_height == crop_height {
        Encoder::new(&mut jpeg, settings.quality)
            .encode(
                &scratch[..],
                crop_width as u16,
                crop_height as u16,
                ColorType::Bgra,
            )
            .map_err(|err| format!("JPEG encode failed: {err}"))?;
    } else {
        let source = ImageRef::new(crop_width, crop_height, &scratch[..], PixelType::U8x4)
            .map_err(|err| format!("Could not prepare the dirty region: {err}"))?;
        let destination = resize_image(resize_slot, target_width, target_height);
        let options = ResizeOptions {
            algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
            mul_div_alpha: false,
            ..ResizeOptions::default()
        };
        Resizer::new()
            .resize(&source, destination, Some(&options))
            .map_err(|err| format!("Could not resize the dirty region: {err}"))?;
        Encoder::new(&mut jpeg, settings.quality)
            .encode(
                destination.buffer(),
                target_width as u16,
                target_height as u16,
                ColorType::Bgra,
            )
            .map_err(|err| format!("JPEG encode failed: {err}"))?;
    }

    Ok(Some(crate::protocol::FrameRegion {
        jpeg,
        width: target_width,
        height: target_height,
        x,
        y,
    }))
}

fn encode_frame(
    raw: RawFrame,
    settings: CaptureSettings,
    tx: &SyncSender<Frame>,
    live: &Arc<LiveSettings>,
    video: &mut LinuxVideoState,
    jpeg: &mut LinuxJpegState,
) -> Result<(), String> {
    let (mut bgra, width, height) = raw_to_bgra(raw)?;

    if video.encode(&mut bgra, width, height, live, settings, tx)? {
        // Video owns the screen; any later JPEG fallback must start with a full
        // frame instead of diffing against a stale pre-video image.
        jpeg.invalidate();
        return Ok(());
    }

    let target_width = width.min(settings.max_width as u32).max(1);
    let target_height =
        ((height as u64 * target_width as u64) / width as u64).max(1) as u32;
    let full_needed = !live.partial()
        || jpeg.last.len() != bgra.len()
        || jpeg.full != Some((width, height, target_width))
        || jpeg.frames_since_full >= 150
        || jpeg.last_full_at.elapsed() >= Duration::from_secs(5);
    if !full_needed {
        let Some((x, y, w, h)) = changed_bbox(&jpeg.last, &bgra, width, height) else {
            return Ok(());
        };
        let screen_area = width as u64 * height as u64;
        if (w as u64 * h as u64) * 100 <= screen_area * 60 {
            if let Some(region) = encode_region(
                &bgra,
                width,
                height,
                (x, y, w, h),
                settings,
                &mut jpeg.crop_scratch,
                &mut jpeg.resize_image,
            )? {
                let _ = tx.try_send(Frame {
                    jpeg: region.jpeg,
                    regions: Vec::new(),
                    width: region.width,
                    height: region.height,
                    x: region.x,
                    y: region.y,
                    screen_width: width,
                    screen_height: height,
                    partial: true,
                    video: false,
                    keyframe: false,
                    pts_ms: crate::util::now_ms(),
                    video_generation: 0,
                });
                jpeg.last.clear();
                jpeg.last.extend_from_slice(&bgra);
                jpeg.frames_since_full += 1;
                return Ok(());
            }
        }
    }

    let jpeg_bytes = encode_full_jpeg(
        &bgra,
        width,
        height,
        target_width,
        target_height,
        settings,
        &mut jpeg.resize_image,
    )?;
    let _ = tx.try_send(Frame {
        jpeg: jpeg_bytes,
        regions: Vec::new(),
        width: target_width,
        height: target_height,
        x: 0,
        y: 0,
        screen_width: width,
        screen_height: height,
        partial: false,
        video: false,
        keyframe: false,
        pts_ms: crate::util::now_ms(),
        video_generation: 0,
    });
    jpeg.last.clear();
    jpeg.last.extend_from_slice(&bgra);
    jpeg.full = Some((width, height, target_width));
    jpeg.frames_since_full = 0;
    jpeg.last_full_at = Instant::now();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_bbox_tracks_only_the_edited_pixels() {
        let mut before = vec![0u8; 4 * 3 * 4];
        let mut after = before.clone();
        let pixel = (2 * 4 + 1) * 4;
        after[pixel + 1] = 200;
        assert_eq!(changed_bbox(&before, &after, 4, 3), Some((1, 2, 1, 1)));
        assert_eq!(changed_bbox(&before, &before, 4, 3), None);
        before[0] = 1;
        assert_eq!(changed_bbox(&before, &after, 4, 3), Some((0, 0, 2, 3)));
    }

    #[test]
    fn parses_xrandr_geometry() {
        assert_eq!(parse_geometry("2560x1600+0+0"), Some((2560, 1600, 0, 0)));
        assert_eq!(
            parse_geometry("1920x1080+1920+0"),
            Some((1920, 1080, 1920, 0))
        );
    }

    #[test]
    fn parses_kscreen_outputs() {
        let json = br#"{"outputs":[
            {"name":"eDP-1","connected":true,"enabled":true,"priority":1,
             "pos":{"x":0,"y":0},"size":{"width":2560,"height":1600}}
        ]}"#;
        let monitors = parse_kscreen(json).expect("kscreen");
        assert_eq!(monitors.len(), 1);
        assert_eq!(monitors[0].width, 2560);
        assert!(monitors[0].primary);
    }

    #[test]
    fn parses_wlr_randr_outputs() {
        let json = br#"[
            {"name":"HDMI-A-1","enabled":true,"position":{"x":1920,"y":0},
             "current_mode":{"width":1920,"height":1080},
             "modes":[{"width":1920,"height":1080}]},
            {"name":"DP-1","enabled":true,"position":{"x":0,"y":0},
             "current_mode":{"width":2560,"height":1440},"modes":[]}
        ]"#;
        let monitors = parse_wlr_randr(json).expect("wlr-randr");
        assert_eq!(monitors.len(), 2);
        assert_eq!(monitors[0].name, "DP-1");
        assert_eq!(monitors[1].x, 1920);
    }

    #[test]
    fn decodes_binary_ppm() {
        let ppm = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";
        let raw = decode_ppm(ppm).expect("ppm");
        assert_eq!((raw.width, raw.height), (2, 1));
        assert_eq!(&raw.bytes[..4], &[0, 0, 255, 255]);
        assert_eq!(&raw.bytes[4..8], &[0, 255, 0, 255]);
    }

    #[test]
    fn crops_a_composited_screenshot_to_a_monitor() {
        let raw = RawFrame::bgra(vec![1; 4 * 4 * 4], 4, 4);
        let monitor = Monitor {
            index: 1,
            name: "DP-2".to_string(),
            x: 2,
            y: 1,
            width: 2,
            height: 2,
            primary: false,
            scale: 1.0,
        };
        let cropped = crop_to_monitor(raw, &monitor);
        assert_eq!((cropped.width, cropped.height), (2, 2));
        assert_eq!(cropped.bytes.len(), 16);
    }
}
