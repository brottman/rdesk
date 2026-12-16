//! Linux screen capture and monitor enumeration.
//!
//! Wayland compositors do not expose the framebuffer to clients. KDE exposes
//! its `org.kde.KWin.ScreenShot2` D-Bus API, which captures a screen into a
//! file descriptor we own. That is enough for the host's full-frame JPEG path;
//! hardware H.264 and dirty-region capture stay Windows-only for now.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use jpeg_encoder::{ColorType, Encoder};
use serde::Deserialize;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{Fd, OwnedValue, Value};

use crate::capture::{LiveSettings, Monitor};
use crate::protocol::Frame;

pub fn enable_dpi_awareness() {}

pub fn monitor_by_name(name: &str) -> Option<Monitor> {
    list_monitors()
        .ok()?
        .into_iter()
        .find(|monitor| monitor.name == name)
}

/// Enumerates displays. KDE's `kscreen-doctor` reports the physical mode size
/// and layout, which is what capture and pointer mapping need. X11 sessions
/// fall back to `xrandr`, and a headless session gets one synthetic display so
/// the viewer can still boot.
pub fn list_monitors() -> Result<Vec<Monitor>, String> {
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

/// A captured raw image and the metadata KWin returned for it.
struct RawFrame {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
}

struct Grabber {
    file: File,
    buffer: Vec<u8>,
}

impl Grabber {
    fn new() -> Result<Self, String> {
        let fd = unsafe { libc::memfd_create(c"rdesk-frame".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!(
                "could not create the capture buffer: {}",
                std::io::Error::last_os_error()
            ));
        }
        let file = unsafe { File::from_raw_fd(fd) };
        Ok(Self {
            file,
            buffer: Vec::new(),
        })
    }

    fn grab(&mut self, proxy: &Proxy<'_>, screen: &str) -> Result<RawFrame, String> {
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|err| format!("could not rewind the capture buffer: {err}"))?;

        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("include-cursor", Value::Bool(true));
        options.insert("native-resolution", Value::Bool(true));

        let borrowed = unsafe { BorrowedFd::borrow_raw(self.file.as_raw_fd()) };
        let reply: HashMap<String, OwnedValue> = if screen.is_empty() || screen == "screen" {
            proxy
                .call("CaptureActiveScreen", &(options, Fd::from(borrowed)))
                .map_err(|err| format!("KDE screen capture failed: {err}"))?
        } else {
            proxy
                .call(
                    "CaptureScreen",
                    &(screen, options, Fd::from(borrowed)),
                )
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

fn field_u32(reply: &HashMap<String, OwnedValue>, key: &str) -> Result<u32, String> {
    reply
        .get(key)
        .and_then(|value| value.downcast_ref::<u32>().ok())
        .ok_or_else(|| format!("KDE screen capture did not return {key}"))
}

pub struct CaptureSession {
    frames: Option<Receiver<Frame>>,
    error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    startup_note: Option<String>,
}

impl CaptureSession {
    pub fn start(monitor: &Monitor, settings: Arc<LiveSettings>) -> Result<Self, String> {
        Self::start_inner(monitor, settings, None)
    }

    pub fn start_with_video(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        _video_tx: Option<tokio::sync::mpsc::UnboundedSender<crate::protocol::ServerMsg>>,
    ) -> Result<Self, String> {
        Self::start_inner(monitor, settings, None)
    }

    pub fn start_desktop(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        _video_tx: Option<tokio::sync::mpsc::UnboundedSender<crate::protocol::ServerMsg>>,
    ) -> Result<Self, String> {
        Self::start_inner(monitor, settings, None)
    }

    fn start_inner(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        startup_note: Option<String>,
    ) -> Result<Self, String> {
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
                        thread_settings,
                        tx,
                        thread_error,
                        thread_stop,
                    )
                } else {
                    capture_loop(
                        &monitor,
                        thread_settings,
                        tx,
                        thread_error,
                        thread_stop,
                    )
                }
            })
            .map_err(|err| format!("could not start the capture thread: {err}"))?;
        Ok(Self {
            frames: Some(rx),
            error,
            stop,
            thread: Some(thread),
            startup_note,
        })
    }

    pub fn take_frames(&mut self) -> Option<Receiver<Frame>> {
        self.frames.take()
    }

    pub fn error_handle(&self) -> Arc<Mutex<Option<String>>> {
        self.error.clone()
    }

    pub fn backend_name(&self) -> &'static str {
        "KDE ScreenShot2"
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
    settings: Arc<LiveSettings>,
    tx: SyncSender<Frame>,
    error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
) {
    let connection = match Connection::session() {
        Ok(connection) => connection,
        Err(err) => {
            set_error(
                &error,
                format!("could not connect to the session bus: {err}"),
            );
            return;
        }
    };
    let proxy = match Proxy::new(
        &connection,
        "org.kde.KWin",
        "/org/kde/KWin/ScreenShot2",
        "org.kde.KWin.ScreenShot2",
    ) {
        Ok(proxy) => proxy,
        Err(err) => {
            set_error(
                &error,
                format!("could not reach KDE screen capture: {err}"),
            );
            return;
        }
    };
    let mut grabber = match Grabber::new() {
        Ok(grabber) => grabber,
        Err(err) => {
            set_error(&error, err);
            return;
        }
    };

    let mut failures = 0u32;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        let raw = match grabber.grab(&proxy, &monitor.name) {
            Ok(raw) => {
                failures = 0;
                raw
            }
            Err(err) => {
                failures += 1;
                // KWin can briefly refuse capture while the session is
                // switching desktops or the compositor is restarting. Give it
                // a few chances before ending the session.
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
        match encode_frame(raw, settings_now, &tx) {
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

/// Captures every KDE screen and composites them into one bounding-box frame.
fn capture_loop_all(
    bounds: &Monitor,
    settings: Arc<LiveSettings>,
    tx: SyncSender<Frame>,
    error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
) {
    let connection = match Connection::session() {
        Ok(connection) => connection,
        Err(err) => {
            set_error(
                &error,
                format!("could not connect to the session bus: {err}"),
            );
            return;
        }
    };
    let proxy = match Proxy::new(
        &connection,
        "org.kde.KWin",
        "/org/kde/KWin/ScreenShot2",
        "org.kde.KWin.ScreenShot2",
    ) {
        Ok(proxy) => proxy,
        Err(err) => {
            set_error(
                &error,
                format!("could not reach KDE screen capture: {err}"),
            );
            return;
        }
    };
    let mut grabber = match Grabber::new() {
        Ok(grabber) => grabber,
        Err(err) => {
            set_error(&error, err);
            return;
        }
    };
    let mut monitors = list_monitors().unwrap_or_default();
    let mut refreshed_at = Instant::now() - Duration::from_secs(3);
    let mut failures = 0u32;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        if refreshed_at.elapsed() >= Duration::from_secs(2) {
            refreshed_at = Instant::now();
            if let Ok(latest) = list_monitors() {
                if !latest.is_empty() {
                    monitors = latest;
                }
            }
        }
        let width = bounds.width.max(1);
        let height = bounds.height.max(1);
        let mut canvas = vec![0u8; width as usize * height as usize * 4];
        let mut failed: Option<String> = None;
        for monitor in &monitors {
            match grabber.grab(&proxy, &monitor.name) {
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
        let raw = match failed {
            None => RawFrame {
                bytes: canvas,
                width,
                height,
                stride: width * 4,
                format: 6,
            },
            Some(err) => {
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
        match encode_frame(raw, settings_now, &tx) {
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

fn encode_frame(
    raw: RawFrame,
    settings: crate::protocol::CaptureSettings,
    tx: &SyncSender<Frame>,
) -> Result<(), String> {
    let (bytes_per_pixel, color, pixel) = match raw.format {
        4 | 5 | 6 => (4usize, ColorType::Bgra, PixelType::U8x4),
        13 => (3usize, ColorType::Rgb, PixelType::U8x3),
        16 | 17 | 18 => (4usize, ColorType::Rgba, PixelType::U8x4),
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
    let mut bytes = raw.bytes;
    let mut packed = Vec::new();
    let data: &mut [u8] = if stride == row_bytes {
        &mut bytes[..row_bytes * raw.height as usize]
    } else {
        packed.resize(row_bytes * raw.height as usize, 0);
        for row in 0..raw.height as usize {
            let source = row * stride;
            let target = row * row_bytes;
            packed[target..target + row_bytes]
                .copy_from_slice(&bytes[source..source + row_bytes]);
        }
        &mut packed[..]
    };

    let target_width = raw.width.min(settings.max_width as u32).max(1);
    let target_height =
        ((raw.height as u64 * target_width as u64) / raw.width as u64).max(1) as u32;

    let mut jpeg = Vec::new();
    if target_width == raw.width && target_height == raw.height {
        Encoder::new(&mut jpeg, settings.quality)
            .encode(data, raw.width as u16, raw.height as u16, color)
            .map_err(|err| format!("JPEG encode failed: {err}"))?;
    } else {
        let source = FirImage::from_slice_u8(raw.width, raw.height, data, pixel)
            .map_err(|err| format!("could not prepare the frame for resizing: {err}"))?;
        let mut destination = FirImage::new(target_width, target_height, pixel);
        let options = ResizeOptions {
            algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
            mul_div_alpha: false,
            ..ResizeOptions::default()
        };
        Resizer::new()
            .resize(&source, &mut destination, Some(&options))
            .map_err(|err| format!("could not resize the frame: {err}"))?;
        Encoder::new(&mut jpeg, settings.quality)
            .encode(
                destination.buffer(),
                target_width as u16,
                target_height as u16,
                color,
            )
            .map_err(|err| format!("JPEG encode failed: {err}"))?;
    }

    let _ = tx.try_send(Frame {
        jpeg,
        regions: Vec::new(),
        width: target_width,
        height: target_height,
        x: 0,
        y: 0,
        screen_width: raw.width,
        screen_height: raw.height,
        partial: false,
        video: false,
        keyframe: false,
        pts_ms: crate::util::now_ms(),
        video_generation: 0,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
