use serde::Serialize;

use crate::engine::protocol::CaptureSettings;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
    };
    use windows_sys::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };

    const MONITORINFOF_PRIMARY: u32 = 1;

    pub fn enable_dpi_awareness() {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    unsafe extern "system" fn enum_monitor(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> i32 {
        let monitors = &mut *(data as *mut Vec<Monitor>);
        let mut info: MONITORINFOEXW = zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut MONITORINFO) != 0 {
            let name = String::from_utf16_lossy(
                &info.szDevice[..info
                    .szDevice
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(info.szDevice.len())],
            );
            let rect = info.monitorInfo.rcMonitor;
            let index = monitors.len();
            monitors.push(Monitor {
                index,
                name,
                x: rect.left,
                y: rect.top,
                width: (rect.right - rect.left).max(1) as u32,
                height: (rect.bottom - rect.top).max(1) as u32,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        1
    }

    pub fn list_monitors() -> Result<Vec<Monitor>, String> {
        let mut monitors: Vec<Monitor> = Vec::new();
        let ok = unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(enum_monitor),
                &mut monitors as *mut _ as LPARAM,
            )
        };
        if ok == 0 || monitors.is_empty() {
            return Err("Could not enumerate display monitors".to_string());
        }
        Ok(monitors)
    }

}

#[cfg(windows)]
pub use windows_impl::{enable_dpi_awareness, list_monitors};

use std::sync::atomic::{AtomicU16, AtomicU8, Ordering};
use std::sync::Arc;

/// Settings shared with the capture callback. They can change while a session
/// is live when the viewer picks a different quality preset.
pub struct LiveSettings {
    fps: AtomicU8,
    quality: AtomicU8,
    max_width: AtomicU16,
}

impl LiveSettings {
    pub fn new(settings: CaptureSettings) -> Self {
        Self {
            fps: AtomicU8::new(settings.fps),
            quality: AtomicU8::new(settings.quality),
            max_width: AtomicU16::new(settings.max_width),
        }
    }

    pub fn set(&self, settings: CaptureSettings) {
        self.fps.store(settings.fps, Ordering::Relaxed);
        self.quality.store(settings.quality, Ordering::Relaxed);
        self.max_width.store(settings.max_width, Ordering::Relaxed);
    }

    pub fn get(&self) -> CaptureSettings {
        CaptureSettings::clamped(
            self.fps.load(Ordering::Relaxed),
            self.quality.load(Ordering::Relaxed),
            self.max_width.load(Ordering::Relaxed),
        )
    }
}

#[cfg(windows)]
mod stream_impl {
    use super::*;
    use std::error::Error;
    use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use fast_image_resize::images::Image as FirImage;
    use fast_image_resize::{PixelType, Resizer};
    use jpeg_encoder::{ColorType, Encoder};
    use windows_capture::capture::{
        CaptureControl, Context, GraphicsCaptureApiHandler,
    };
    use windows_capture::frame::Frame as WgcFrame;
    use windows_capture::graphics_capture_api::InternalCaptureControl;
    use windows_capture::monitor::Monitor as WgcMonitor;
    use windows_capture::settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    };

    type CaptureError = Box<dyn Error + Send + Sync>;

    pub struct CaptureSession {
        control: Option<CaptureControl<WgcHandler, CaptureError>>,
        frames: Option<Receiver<crate::engine::protocol::Frame>>,
        error: Arc<Mutex<Option<String>>>,
    }

    impl CaptureSession {
        pub fn start(monitor: &Monitor, settings: Arc<LiveSettings>) -> Result<Self, String> {
            let by_name = WgcMonitor::enumerate().ok().and_then(|monitors| {
                monitors.into_iter().find(|candidate| {
                    candidate
                        .device_name()
                        .map(|name| name == monitor.name)
                        .unwrap_or(false)
                })
            });
            let wgc_monitor = by_name
                .or_else(|| WgcMonitor::from_index(monitor.index + 1).ok())
                .ok_or_else(|| {
                    format!("Could not select display {} for capture", monitor.index + 1)
                })?;
            let (frame_tx, frame_rx) = sync_channel(3);
            let error = Arc::new(Mutex::new(None));
            let make_settings = |border: DrawBorderSettings| {
                Settings::new(
                    wgc_monitor,
                    CursorCaptureSettings::WithCursor,
                    border,
                    SecondaryWindowSettings::Include,
                    MinimumUpdateIntervalSettings::Custom(Duration::from_millis(10)),
                    DirtyRegionSettings::Default,
                    ColorFormat::Bgra8,
                    (settings.clone(), frame_tx.clone(), error.clone()),
                )
            };
            // Hiding the capture border needs Windows 11. Fall back to the
            // system default on older Windows builds so streaming still starts.
            let control = match WgcHandler::start_free_threaded(make_settings(
                DrawBorderSettings::WithoutBorder,
            )) {
                Ok(control) => control,
                Err(first) => WgcHandler::start_free_threaded(make_settings(
                    DrawBorderSettings::Default,
                ))
                .map_err(|second| {
                    format!(
                        "Could not start Windows Graphics Capture: {first}; fallback failed: {second}"
                    )
                })?,
            };
            Ok(Self {
                control: Some(control),
                frames: Some(frame_rx),
                error,
            })
        }

        pub fn take_frames(&mut self) -> Option<Receiver<crate::engine::protocol::Frame>> {
            self.frames.take()
        }

        pub fn error_handle(&self) -> Arc<Mutex<Option<String>>> {
            self.error.clone()
        }

        pub fn stop(&mut self) {
            if let Some(control) = self.control.take() {
                let _ = control.stop();
            }
            self.frames.take();
        }
    }

    impl Drop for CaptureSession {
        fn drop(&mut self) {
            self.stop();
        }
    }

    struct WgcHandler {
        settings: Arc<LiveSettings>,
        tx: SyncSender<crate::engine::protocol::Frame>,
        error: Arc<Mutex<Option<String>>>,
        scratch: Vec<u8>,
        last_encoded: Instant,
    }

    impl GraphicsCaptureApiHandler for WgcHandler {
        type Flags = (
            Arc<LiveSettings>,
            SyncSender<crate::engine::protocol::Frame>,
            Arc<Mutex<Option<String>>>,
        );
        type Error = CaptureError;

        fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
            let (settings, tx, error) = ctx.flags;
            Ok(Self {
                settings,
                tx,
                error,
                scratch: Vec::new(),
                last_encoded: Instant::now() - Duration::from_secs(1),
            })
        }

        fn on_frame_arrived(
            &mut self,
            frame: &mut WgcFrame,
            _capture_control: InternalCaptureControl,
        ) -> Result<(), Self::Error> {
            let settings = self.settings.get();
            let interval = Duration::from_millis(1000 / settings.fps.max(5) as u64);
            if self.last_encoded.elapsed() < interval {
                return Ok(());
            }
            self.last_encoded = Instant::now();
            if let Err(err) = self.encode_frame(frame, settings) {
                if let Ok(mut slot) = self.error.lock() {
                    *slot = Some(err.clone());
                }
                return Err(err.into());
            }
            Ok(())
        }
    }

    impl WgcHandler {
        fn encode_frame(&mut self, frame: &mut WgcFrame, settings: CaptureSettings) -> Result<(), String> {
            let buffer = frame.buffer().map_err(|e| format!("Could not map the captured frame: {e}"))?;
            let width = buffer.width();
            let height = buffer.height();
            if width == 0 || height == 0 {
                return Ok(());
            }
            let data = buffer.as_nopadding_buffer(&mut self.scratch);
            let target_width = width.min(settings.max_width as u32).max(1);
            let target_height = ((height as u64 * target_width as u64) / width as u64).max(1) as u32;

            let mut jpeg = Vec::new();
            if target_width == width {
                let encoder = Encoder::new(&mut jpeg, settings.quality);
                encoder
                    .encode(data, width as u16, height as u16, ColorType::Bgra)
                    .map_err(|e| format!("JPEG encode failed: {e}"))?;
                let frame = crate::engine::protocol::Frame {
                    jpeg,
                    width,
                    height,
                };
                let _ = self.tx.try_send(frame);
            } else {
                let source = FirImage::from_vec_u8(
                    width,
                    height,
                    data.to_vec(),
                    PixelType::U8x4,
                )
                .map_err(|e| format!("Could not prepare frame for resizing: {e}"))?;
                let mut destination = FirImage::new(target_width, target_height, PixelType::U8x4);
                Resizer::new()
                    .resize(&source, &mut destination, None)
                    .map_err(|e| format!("Could not resize the captured frame: {e}"))?;
                let encoder = Encoder::new(&mut jpeg, settings.quality);
                encoder
                    .encode(
                        destination.buffer(),
                        target_width as u16,
                        target_height as u16,
                        ColorType::Bgra,
                    )
                    .map_err(|e| format!("JPEG encode failed: {e}"))?;
                let frame = crate::engine::protocol::Frame {
                    jpeg,
                    width: target_width,
                    height: target_height,
                };
                let _ = self.tx.try_send(frame);
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use stream_impl::CaptureSession;

#[cfg(not(windows))]
pub struct CaptureSession;

#[cfg(not(windows))]
impl CaptureSession {
    pub fn start(_monitor: &Monitor, _settings: Arc<LiveSettings>) -> Result<Self, String> {
        Err("Rottman Desk screen capture currently supports Windows only".to_string())
    }

    pub fn take_frames(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<crate::engine::protocol::Frame>> {
        None
    }

    pub fn error_handle(&self) -> Arc<std::sync::Mutex<Option<String>>> {
        Arc::new(std::sync::Mutex::new(None))
    }

    pub fn stop(&mut self) {}
}

#[cfg(not(windows))]
mod other {
    use super::*;

    pub fn enable_dpi_awareness() {}

    pub fn list_monitors() -> Result<Vec<Monitor>, String> {
        Err("Rottman Desk screen capture currently supports Windows only".to_string())
    }
}

#[cfg(not(windows))]
pub use other::{enable_dpi_awareness, list_monitors};

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::engine::protocol::CaptureSettings;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn capture_smoke_frame() {
        let monitors = list_monitors().expect("monitors");
        let live = Arc::new(LiveSettings::new(CaptureSettings::clamped(15, 72, 1600)));
        let mut session = CaptureSession::start(&monitors[0], live).expect("capture session");
        let frames = session.take_frames().expect("frame receiver");
        let frame = frames
            .recv_timeout(Duration::from_secs(5))
            .expect("a captured frame");
        assert!(frame.width > 0 && frame.height > 0);
        assert!(frame.jpeg.len() > 1000);
        let out = std::path::Path::new("D:\\rea-reference\\capture-smoke.jpg");
        std::fs::write(out, &frame.jpeg).expect("write frame");
        eprintln!(
            "captured {}x{} jpeg {} bytes at {}",
            frame.width,
            frame.height,
            frame.jpeg.len(),
            out.display()
        );
        session.stop();
    }
}
