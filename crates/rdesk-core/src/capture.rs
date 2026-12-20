use serde::Serialize;

use crate::protocol::CaptureSettings;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    /// Windows display scaling for this monitor (`1.0` at 100%). Display
    /// fitting uses it to keep the remote desktop's logical size equal to the
    /// viewer's window instead of matching the viewer's physical pixels.
    pub scale: f32,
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
        GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        MDT_EFFECTIVE_DPI,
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
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            let dpi_ok =
                unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0;
            let scale = if dpi_ok && dpi_x >= 48 {
                dpi_x as f32 / 96.0
            } else {
                1.0
            };
            monitors.push(Monitor {
                index,
                name,
                x: rect.left,
                y: rect.top,
                width: (rect.right - rect.left).max(1) as u32,
                height: (rect.bottom - rect.top).max(1) as u32,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                scale,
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

    pub fn list_monitors_fresh() -> Result<Vec<Monitor>, String> {
        list_monitors()
    }

    /// Looks a monitor up by its device name (`\\.\DISPLAY1`). Used after a
    /// resolution change to refresh the cached geometry.
    pub fn monitor_by_name(name: &str) -> Option<Monitor> {
        list_monitors()
            .ok()?
            .into_iter()
            .find(|monitor| monitor.name == name)
    }

}

/// Sentinel `monitor_index` selecting the composite of every display as one
/// bounding-box virtual desktop.
pub const ALL_MONITORS_INDEX: usize = 1000;

/// Builds the synthetic monitor representing every nominated display's bounding
/// box (the same geometry as the Windows virtual desktop). Capture treats this
/// as "all displays"; input maps normalized coordinates across the whole box.
pub fn all_monitors_monitor(monitors: &[Monitor]) -> Option<Monitor> {
    let first = monitors.first()?;
    let mut left = first.x;
    let mut top = first.y;
    let mut right = first.x.saturating_add(first.width as i32);
    let mut bottom = first.y.saturating_add(first.height as i32);
    for monitor in &monitors[1..] {
        left = left.min(monitor.x);
        top = top.min(monitor.y);
        right = right.max(monitor.x.saturating_add(monitor.width as i32));
        bottom = bottom.max(monitor.y.saturating_add(monitor.height as i32));
    }
    Some(Monitor {
        index: ALL_MONITORS_INDEX,
        name: "All displays".to_string(),
        x: left,
        y: top,
        width: (right - left).max(1) as u32,
        height: (bottom - top).max(1) as u32,
        primary: false,
        scale: 1.0,
    })
}

/// Resolve a saved `monitor_index` against the current monitor list, including
/// the all-displays sentinel. Falls back to primary/first like the old lookup.
pub fn choose_monitor(monitors: &[Monitor], index: usize) -> Option<Monitor> {
    if index == ALL_MONITORS_INDEX {
        return all_monitors_monitor(monitors);
    }
    monitors
        .iter()
        .find(|monitor| monitor.index == index)
        .or_else(|| monitors.iter().find(|monitor| monitor.primary))
        .or_else(|| monitors.first())
        .cloned()
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn monitor(index: usize, x: i32, y: i32, width: u32, height: u32, primary: bool) -> Monitor {
        Monitor {
            index,
            name: format!("DISPLAY{index}"),
            x,
            y,
            width,
            height,
            primary,
            scale: 1.0,
        }
    }

    #[test]
    fn all_displays_bounds_cover_the_virtual_desktop() {
        let monitors = vec![
            monitor(0, 0, 0, 1920, 1080, true),
            monitor(1, 1920, -200, 2560, 1440, false),
        ];
        let all = all_monitors_monitor(&monitors).expect("all monitor");
        assert_eq!(all.index, ALL_MONITORS_INDEX);
        assert_eq!((all.x, all.y), (0, -200));
        assert_eq!((all.width, all.height), (4480, 1440));
    }

    #[test]
    fn choose_monitor_supports_the_all_sentinel() {
        let monitors = vec![monitor(0, 0, 0, 1280, 720, true), monitor(1, 1280, 0, 1280, 720, false)];
        let all = choose_monitor(&monitors, ALL_MONITORS_INDEX).expect("all");
        assert_eq!((all.width, all.height), (2560, 720));
        let selected = choose_monitor(&monitors, 1).expect("display 2");
        assert_eq!(selected.index, 1);
        let fallback = choose_monitor(&monitors, 7).expect("fallback");
        assert_eq!(fallback.index, 0);
    }
}

#[cfg(windows)]
pub use windows_impl::{
    enable_dpi_awareness, list_monitors, list_monitors_fresh, monitor_by_name,
};

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;
#[cfg(not(target_os = "linux"))]
use std::sync::Arc;

/// Settings shared with the capture callback. They can change while a session
/// is live when the viewer picks a different quality preset.
pub struct LiveSettings {
    fps: AtomicU8,
    quality: AtomicU8,
    max_width: AtomicU16,
    /// When false the capture thread leaves the pointer out of the frame and
    /// publishes its shape for the viewer's local cursor instead.
    draw_cursor: AtomicBool,
    /// Both ends understand dirty-region frames.
    partial: AtomicBool,
    /// The viewer can decode hardware H.264 frames.
    video: AtomicBool,
    /// Set by the viewer when it drops a video frame.
    force_keyframe: AtomicBool,
    cursor_shape: Mutex<&'static str>,
    capture_ms: AtomicU32,
    encode_ms: AtomicU32,
    /// Encoded H.264 frames the viewer's frame channel refused.
    video_drops: AtomicU32,
    /// H.264 deltas held back after a lost reference until the next keyframe.
    video_discards: AtomicU32,
    /// Encoded frames handed to the session writer, and how many were IDRs.
    video_frames: AtomicU32,
    video_keyframes: AtomicU32,
    video_idrs: AtomicU32,
    /// Largest encoded access unit seen, for buffer/allocation diagnostics.
    video_max_bytes: AtomicU32,
    video_max_nals: AtomicU32,
    video_max_slices: AtomicU32,
    /// Frames accepted by the encoder and frames it refused even after draining.
    video_inputs: AtomicU32,
    video_refused: AtomicU32,
    /// Samples the encoder returned out of presentation order (B-frames).
    video_pts_regressions: AtomicU64,
    /// Host transport queue/drop and write-latency diagnostics.
    frame_queue_drops: AtomicU64,
    video_queue_stalls: AtomicU64,
    video_queue_stall_us: AtomicU64,
    frame_queue_peak: AtomicU64,
    ctrl_queue_peak: AtomicU64,
    output_frames: AtomicU64,
    output_frame_us: AtomicU64,
    output_ctrl: AtomicU64,
    output_ctrl_us: AtomicU64,
    notes: Mutex<Vec<String>>,
}

/// Host-side transport queue and write-latency counters for one interval.
#[derive(Debug, Clone, Copy, Default)]
pub struct TransportDiagnostics {
    pub frame_drops: u64,
    pub video_stalls: u64,
    pub video_stall_ms: u64,
    pub max_frame_queue: u64,
    pub max_ctrl_queue: u64,
    pub output_frames: u64,
    pub output_frame_us: u64,
    pub output_ctrl: u64,
    pub output_ctrl_us: u64,
}

/// Counters for the periodic H.264 diagnostic line.
#[derive(Debug, Clone, Copy, Default)]
pub struct VideoDiagnostics {
    pub drops: u32,
    pub discards: u32,
    pub frames: u32,
    pub keyframes: u32,
    pub idrs: u32,
    pub max_bytes: u32,
    pub max_nals: u16,
    pub max_slices: u16,
    pub pts_regressions: u64,
    pub inputs: u32,
    pub refused: u32,
}

impl LiveSettings {
    pub fn new(settings: CaptureSettings) -> Self {
        Self {
            fps: AtomicU8::new(settings.fps),
            quality: AtomicU8::new(settings.quality),
            max_width: AtomicU16::new(settings.max_width),
            draw_cursor: AtomicBool::new(true),
            partial: AtomicBool::new(false),
            video: AtomicBool::new(false),
            force_keyframe: AtomicBool::new(false),
            cursor_shape: Mutex::new("default"),
            capture_ms: AtomicU32::new(0),
            encode_ms: AtomicU32::new(0),
            video_drops: AtomicU32::new(0),
            video_discards: AtomicU32::new(0),
            video_frames: AtomicU32::new(0),
            video_keyframes: AtomicU32::new(0),
            video_idrs: AtomicU32::new(0),
            video_max_bytes: AtomicU32::new(0),
            video_max_nals: AtomicU32::new(0),
            video_max_slices: AtomicU32::new(0),
            video_inputs: AtomicU32::new(0),
            video_refused: AtomicU32::new(0),
            video_pts_regressions: AtomicU64::new(0),
            frame_queue_drops: AtomicU64::new(0),
            video_queue_stalls: AtomicU64::new(0),
            video_queue_stall_us: AtomicU64::new(0),
            frame_queue_peak: AtomicU64::new(0),
            ctrl_queue_peak: AtomicU64::new(0),
            output_frames: AtomicU64::new(0),
            output_frame_us: AtomicU64::new(0),
            output_ctrl: AtomicU64::new(0),
            output_ctrl_us: AtomicU64::new(0),
            notes: Mutex::new(Vec::new()),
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

    pub fn set_draw_cursor(&self, draw: bool) {
        self.draw_cursor.store(draw, Ordering::Relaxed);
    }

    pub fn draw_cursor(&self) -> bool {
        self.draw_cursor.load(Ordering::Relaxed)
    }

    pub fn set_partial(&self, partial: bool) {
        self.partial.store(partial, Ordering::Relaxed);
    }

    pub fn partial(&self) -> bool {
        self.partial.load(Ordering::Relaxed)
    }

    pub fn set_video(&self, video: bool) {
        self.video.store(video, Ordering::Relaxed);
    }

    pub fn video(&self) -> bool {
        self.video.load(Ordering::Relaxed)
    }

    pub fn request_keyframe(&self) {
        self.force_keyframe.store(true, Ordering::Relaxed);
    }

    pub fn take_keyframe(&self) -> bool {
        self.force_keyframe.swap(false, Ordering::Relaxed)
    }

    pub fn set_cursor_shape(&self, shape: &'static str) {
        if let Ok(mut slot) = self.cursor_shape.lock() {
            *slot = shape;
        }
    }

    pub fn cursor_shape(&self) -> &'static str {
        self.cursor_shape
            .lock()
            .map(|shape| *shape)
            .unwrap_or("default")
    }

    pub fn set_timings(&self, capture_ms: f32, encode_ms: f32) {
        self.capture_ms
            .store(capture_ms.to_bits(), Ordering::Relaxed);
        self.encode_ms.store(encode_ms.to_bits(), Ordering::Relaxed);
    }

    pub fn timings(&self) -> (f32, f32) {
        (
            f32::from_bits(self.capture_ms.load(Ordering::Relaxed)),
            f32::from_bits(self.encode_ms.load(Ordering::Relaxed)),
        )
    }

    pub fn note_video_drop(&self) {
        self.video_drops.fetch_add(1, Ordering::Relaxed);
    }

    pub fn note_video_discard(&self) {
        self.video_discards.fetch_add(1, Ordering::Relaxed);
    }

    pub fn note_video_frame(
        &self,
        keyframe: bool,
        idr: bool,
        bytes: usize,
        nals: u16,
        slices: u16,
    ) {
        self.video_frames.fetch_add(1, Ordering::Relaxed);
        if keyframe {
            self.video_keyframes.fetch_add(1, Ordering::Relaxed);
        }
        if idr {
            self.video_idrs.fetch_add(1, Ordering::Relaxed);
        }
        self.video_max_bytes
            .fetch_max(bytes.min(u32::MAX as usize) as u32, Ordering::Relaxed);
        self.video_max_nals
            .fetch_max(nals as u32, Ordering::Relaxed);
        self.video_max_slices
            .fetch_max(slices as u32, Ordering::Relaxed);
    }

    pub fn set_video_pts_regressions(&self, count: u64) {
        self.video_pts_regressions.store(count, Ordering::Relaxed);
    }

    pub fn set_video_input_stats(&self, inputs: u64, refused: u64) {
        self.video_inputs
            .store(inputs.min(u32::MAX as u64) as u32, Ordering::Relaxed);
        self.video_refused
            .store(refused.min(u32::MAX as u64) as u32, Ordering::Relaxed);
    }

    /// Forwarded frames, IDRs, largest access unit, refused frames, and held
    /// deltas. The keyframe ratio tells whether the encoder is really emitting
    /// a delta chain or marking most samples as clean points.
    pub fn video_diagnostics(&self) -> VideoDiagnostics {
        VideoDiagnostics {
            drops: self.video_drops.load(Ordering::Relaxed),
            discards: self.video_discards.load(Ordering::Relaxed),
            frames: self.video_frames.load(Ordering::Relaxed),
            keyframes: self.video_keyframes.load(Ordering::Relaxed),
            idrs: self.video_idrs.load(Ordering::Relaxed),
            max_bytes: self.video_max_bytes.load(Ordering::Relaxed),
            max_nals: self.video_max_nals.load(Ordering::Relaxed).min(u16::MAX as u32) as u16,
            max_slices: self
                .video_max_slices
                .load(Ordering::Relaxed)
                .min(u16::MAX as u32) as u16,
            pts_regressions: self.video_pts_regressions.load(Ordering::Relaxed),
            inputs: self.video_inputs.load(Ordering::Relaxed),
            refused: self.video_refused.load(Ordering::Relaxed),
        }
    }

    /// A stale JPEG frame was dropped because the viewer frame queue was full.
    pub fn note_frame_queue_drop(&self) {
        self.frame_queue_drops.fetch_add(1, Ordering::Relaxed);
    }

    /// A video frame had to wait for the viewer frame queue.
    pub fn note_video_queue_stall(&self, waited: std::time::Duration) {
        self.video_queue_stalls.fetch_add(1, Ordering::Relaxed);
        self.video_queue_stall_us
            .fetch_add(waited.as_micros().min(u64::MAX as u128) as u64, Ordering::Relaxed);
    }

    /// Records current host-side frame and control queue depths.
    pub fn observe_queues(&self, frames: usize, ctrl: usize) {
        self.frame_queue_peak
            .fetch_max(frames as u64, Ordering::Relaxed);
        self.ctrl_queue_peak
            .fetch_max(ctrl as u64, Ordering::Relaxed);
    }

    /// Records how long a record write to the transport took.
    pub fn note_output_write(&self, is_frame: bool, elapsed: std::time::Duration) {
        let micros = elapsed.as_micros().min(u64::MAX as u128) as u64;
        if is_frame {
            self.output_frames.fetch_add(1, Ordering::Relaxed);
            self.output_frame_us.fetch_add(micros, Ordering::Relaxed);
        } else {
            self.output_ctrl.fetch_add(1, Ordering::Relaxed);
            self.output_ctrl_us.fetch_add(micros, Ordering::Relaxed);
        }
    }

    /// Returns and resets the transport counters for the next report interval.
    pub fn take_transport_diagnostics(&self) -> TransportDiagnostics {
        TransportDiagnostics {
            frame_drops: self.frame_queue_drops.swap(0, Ordering::Relaxed),
            video_stalls: self.video_queue_stalls.swap(0, Ordering::Relaxed),
            video_stall_ms: self.video_queue_stall_us.swap(0, Ordering::Relaxed) / 1000,
            max_frame_queue: self.frame_queue_peak.swap(0, Ordering::Relaxed),
            max_ctrl_queue: self.ctrl_queue_peak.swap(0, Ordering::Relaxed),
            output_frames: self.output_frames.swap(0, Ordering::Relaxed),
            output_frame_us: self.output_frame_us.swap(0, Ordering::Relaxed),
            output_ctrl: self.output_ctrl.swap(0, Ordering::Relaxed),
            output_ctrl_us: self.output_ctrl_us.swap(0, Ordering::Relaxed),
        }
    }

    /// One-shot diagnostics from the capture supervisor, surfaced in the
    /// host log by the session loop.
    pub fn note(&self, message: impl Into<String>) {
        if let Ok(mut notes) = self.notes.lock() {
            if notes.len() < 8 {
                notes.push(message.into());
            }
        }
    }

    pub fn take_notes(&self) -> Vec<String> {
        self.notes
            .lock()
            .map(|mut notes| notes.drain(..).collect())
            .unwrap_or_default()
    }
}

#[cfg(windows)]
mod stream_impl {
    use super::*;
    use std::error::Error;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
    use std::sync::Mutex;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use fast_image_resize::images::{Image as FirImage, ImageRef};
    use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
    use jpeg_encoder::{ColorType, Encoder};
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };
    use windows_capture::capture::{
        CaptureControl, Context, GraphicsCaptureApiHandler,
    };
    use windows::core::Interface;
    use windows::Win32::Foundation::{HMODULE, RECT};
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Resource,
        ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
        DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
        DXGI_OUTDUPL_MOVE_RECT,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    use windows_capture::frame::Frame as WgcFrame;
    use windows_capture::graphics_capture_api::InternalCaptureControl;
    use windows_capture::monitor::Monitor as WgcMonitor;
    use windows_capture::settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    };

    use crate::desktop;
    use crate::video::{EncodedFrame, H264Config, H264Encoder};

    type CaptureError = Box<dyn Error + Send + Sync>;
    type VideoTx = Option<tokio::sync::mpsc::UnboundedSender<crate::protocol::ServerMsg>>;

    /// Keeps the console display on while a viewer is attached. A monitor that
    /// powers down stops DXGI from presenting frames, which freezes the remote
    /// image even though the machine and the input path keep working.
    fn keep_display_awake() {
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
    }

    /// Drops the display keep-awake request when the capture thread retires.
    fn allow_display_sleep() {
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }

    fn send_video_mode(
        video_tx: &VideoTx,
        enabled: bool,
        codec: &str,
        width: u32,
        height: u32,
        generation: u16,
    ) {
        if let Some(tx) = video_tx {
            let _ = tx.send(crate::protocol::ServerMsg::VideoMode {
                enabled,
                codec: codec.to_string(),
                width,
                height,
                generation,
            });
        }
    }

    fn push_video_frame(
        frame_tx: &SyncSender<crate::protocol::Frame>,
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
            .try_send(crate::protocol::Frame {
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

    pub struct CaptureSession {
        backend: Backend,
        frames: Option<Receiver<crate::protocol::Frame>>,
        error: Arc<Mutex<Option<String>>>,
        startup_note: Option<String>,
    }

    enum Backend {
        Wgc(Option<CaptureControl<WgcHandler, CaptureError>>),
        Gdi(GdiCapture),
        Desktop(GdiCapture),
    }

    struct GdiCapture {
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl CaptureSession {
        pub fn start(monitor: &Monitor, settings: Arc<LiveSettings>) -> Result<Self, String> {
            Self::start_with_video(monitor, settings, None)
        }

        pub fn start_with_video(
            monitor: &Monitor,
            settings: Arc<LiveSettings>,
            video_tx: VideoTx,
        ) -> Result<Self, String> {
            let (frame_tx, frame_rx) = sync_channel(if settings.video() { 8 } else { 1 });
            let error = Arc::new(Mutex::new(None));

            // Composite "all displays" is a virtual-desktop BitBlt; WGC only
            // captures one monitor item.
            if monitor.index == super::ALL_MONITORS_INDEX {
                let stop = Arc::new(AtomicBool::new(false));
                let thread = start_gdi(
                    monitor,
                    settings,
                    frame_tx,
                    error.clone(),
                    stop.clone(),
                    video_tx,
                )?;
                return Ok(Self {
                    backend: Backend::Gdi(GdiCapture {
                        stop,
                        thread: Some(thread),
                    }),
                    frames: Some(frame_rx),
                    error,
                    startup_note: Some(
                        "GDI capture of all displays (hardware H.264 when available)"
                            .to_string(),
                    ),
                });
            }

            match start_wgc(monitor, settings.clone(), frame_tx.clone(), error.clone(), true) {
                Ok(control) => Ok(Self {
                    backend: Backend::Wgc(Some(control)),
                    frames: Some(frame_rx),
                    error,
                    startup_note: None,
                }),
                Err(wgc_error) => {
                    let stop = Arc::new(AtomicBool::new(false));
                    let thread = start_gdi(
                        monitor,
                        settings,
                        frame_tx,
                        error.clone(),
                        stop.clone(),
                        video_tx,
                    )?;
                    Ok(Self {
                        backend: Backend::Gdi(GdiCapture {
                            stop,
                            thread: Some(thread),
                        }),
                        frames: Some(frame_rx),
                        error,
                        startup_note: Some(wgc_error),
                    })
                }
            }
        }

        pub fn take_frames(&mut self) -> Option<Receiver<crate::protocol::Frame>> {
            self.frames.take()
        }

        /// Capture the active desktop. WGC runs while the normal desktop is
        /// active; GDI takes over for Winlogon/UAC and whenever the pointer has
        /// to stay in the frame (view-only or an older viewer).
        pub fn start_desktop(
            monitor: &Monitor,
            settings: Arc<LiveSettings>,
            video_tx: VideoTx,
        ) -> Result<Self, String> {
            let (frame_tx, frame_rx) = sync_channel(if settings.video() { 8 } else { 1 });
            let error = Arc::new(Mutex::new(None));
            let stop = Arc::new(AtomicBool::new(false));
            if monitor.index == super::ALL_MONITORS_INDEX {
                let thread = start_desktop_gdi(
                    monitor,
                    settings,
                    frame_tx,
                    error.clone(),
                    stop.clone(),
                    video_tx,
                )?;
                return Ok(Self {
                    backend: Backend::Desktop(GdiCapture {
                        stop,
                        thread: Some(thread),
                    }),
                    frames: Some(frame_rx),
                    error,
                    startup_note: Some(
                        "GDI capture of all displays (hardware H.264 when available)"
                            .to_string(),
                    ),
                });
            }
            let thread = start_desktop_hybrid(
                monitor,
                settings,
                frame_tx,
                error.clone(),
                stop.clone(),
                video_tx,
            )?;
            Ok(Self {
                backend: Backend::Desktop(GdiCapture {
                    stop,
                    thread: Some(thread),
                }),
                frames: Some(frame_rx),
                error,
                startup_note: Some("DXGI on the normal desktop, GDI for secure desktops".to_string()),
            })
        }

        pub fn error_handle(&self) -> Arc<Mutex<Option<String>>> {
            self.error.clone()
        }

        pub fn backend_name(&self) -> &'static str {
            match &self.backend {
                Backend::Wgc(_) => "Windows Graphics Capture",
                Backend::Gdi(_) => "GDI BitBlt fallback",
                Backend::Desktop(_) => "DXGI + GDI desktop capture",
            }
        }

        pub fn startup_note(&self) -> Option<&str> {
            self.startup_note.as_deref()
        }

        pub fn stop(&mut self) {
            match &mut self.backend {
                Backend::Wgc(control) => {
                    if let Some(control) = control.take() {
                        let _ = control.stop();
                    }
                }
                Backend::Gdi(gdi) | Backend::Desktop(gdi) => {
                    gdi.stop.store(true, Ordering::Relaxed);
                    if let Some(thread) = gdi.thread.take() {
                        let _ = thread.join();
                    }
                }
            }
            self.frames.take();
        }
    }

    impl Drop for CaptureSession {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn start_wgc(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        frame_tx: SyncSender<crate::protocol::Frame>,
        error: Arc<Mutex<Option<String>>>,
        cursor: bool,
    ) -> Result<CaptureControl<WgcHandler, CaptureError>, String> {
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
        let make_settings = |border: DrawBorderSettings| {
            Settings::new(
                wgc_monitor,
                if cursor {
                    CursorCaptureSettings::WithCursor
                } else {
                    CursorCaptureSettings::WithoutCursor
                },
                border,
                SecondaryWindowSettings::Include,
                MinimumUpdateIntervalSettings::Custom(Duration::from_millis(10)),
                DirtyRegionSettings::Default,
                ColorFormat::Bgra8,
                (settings.clone(), frame_tx.clone(), error.clone()),
            )
        };
        // Hiding the capture border needs Windows 11. Fall back to the system
        // default on older Windows builds so streaming still starts.
        match WgcHandler::start_free_threaded(make_settings(DrawBorderSettings::WithoutBorder)) {
            Ok(control) => Ok(control),
            Err(first) => WgcHandler::start_free_threaded(make_settings(
                DrawBorderSettings::Default,
            ))
            .map_err(|second| {
                format!(
                    "Windows Graphics Capture failed ({first}); retry failed ({second})"
                )
            }),
        }
    }

    struct WgcHandler {
        settings: Arc<LiveSettings>,
        tx: SyncSender<crate::protocol::Frame>,
        error: Arc<Mutex<Option<String>>>,
        scratch: Vec<u8>,
        resize_image: Option<FirImage<'static>>,
        last_encoded: Instant,
    }

    impl GraphicsCaptureApiHandler for WgcHandler {
        type Flags = (
            Arc<LiveSettings>,
            SyncSender<crate::protocol::Frame>,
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
                resize_image: None,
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
            let started = Instant::now();
            let buffer = frame.buffer().map_err(|e| format!("Could not map the captured frame: {e}"))?;
            let width = buffer.width();
            let height = buffer.height();
            if width == 0 || height == 0 {
                return Ok(());
            }
            if !self.settings.draw_cursor() {
                self.settings.set_cursor_shape(current_cursor_shape());
            }
            let data = buffer.as_nopadding_buffer(&mut self.scratch);
            let capture_ms = started.elapsed().as_secs_f32() * 1000.0;
            let encoded = Instant::now();
            let result = encode_bgra(
                data,
                width,
                height,
                settings,
                &self.tx,
                &mut self.resize_image,
            );
            self.settings.set_timings(
                capture_ms,
                encoded.elapsed().as_secs_f32() * 1000.0,
            );
            result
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

    fn encode_bgra(
        data: &[u8],
        width: u32,
        height: u32,
        settings: CaptureSettings,
        tx: &SyncSender<crate::protocol::Frame>,
        resize_image_slot: &mut Option<FirImage<'static>>,
    ) -> Result<(), String> {
        let target_width = width.min(settings.max_width as u32).max(1);
        let target_height = ((height as u64 * target_width as u64) / width as u64).max(1) as u32;

        let mut jpeg = Vec::new();
        if target_width == width {
            let encoder = Encoder::new(&mut jpeg, settings.quality);
            encoder
                .encode(data, width as u16, height as u16, ColorType::Bgra)
                .map_err(|e| format!("JPEG encode failed: {e}"))?;
            let frame = crate::protocol::Frame {
                jpeg,
                regions: Vec::new(),
                width,
                height,
                x: 0,
                y: 0,
                screen_width: width,
                screen_height: height,
                partial: false,
                video: false,
                keyframe: false,
                pts_ms: 0,
                video_generation: 0,
            };
            let _ = tx.try_send(frame);
        } else {
            // Resize straight out of the capture buffer instead of copying it,
            // and reuse the destination image across frames.
            let source = ImageRef::new(width, height, data, PixelType::U8x4)
                .map_err(|e| format!("Could not prepare frame for resizing: {e}"))?;
            let destination = resize_image(resize_image_slot, target_width, target_height);
            // Bilinear is close to the previous Lanczos3 result at screen
            // sizes and noticeably cheaper. Alpha is opaque for a desktop
            // capture, so skip the alpha weighting as well.
            let options = ResizeOptions {
                algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
                mul_div_alpha: false,
                ..ResizeOptions::default()
            };
            Resizer::new()
                .resize(&source, destination, Some(&options))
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
            let frame = crate::protocol::Frame {
                jpeg,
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
                pts_ms: 0,
                video_generation: 0,
            };
            let _ = tx.try_send(frame);
        }
        Ok(())
    }

    /// Encodes one dirty rectangle in screen coordinates. The crop is resized
    /// to the same scale as a full frame so the viewer can paint it straight
    /// onto the persistent canvas without extra scaling.
    fn encode_region(
        data: &[u8],
        screen_width: u32,
        screen_height: u32,
        rect: (u32, u32, u32, u32),
        settings: CaptureSettings,
        scratch: &mut Vec<u8>,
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
                .map_err(|e| format!("JPEG encode failed: {e}"))?;
        } else {
            let source = FirImage::from_slice_u8(
                crop_width,
                crop_height,
                &mut scratch[..],
                PixelType::U8x4,
            )
            .map_err(|e| format!("Could not prepare the dirty region: {e}"))?;
            let mut destination = FirImage::new(target_width, target_height, PixelType::U8x4);
            let options = ResizeOptions {
                algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
                mul_div_alpha: false,
                ..ResizeOptions::default()
            };
            Resizer::new()
                .resize(&source, &mut destination, Some(&options))
                .map_err(|e| format!("Could not resize the dirty region: {e}"))?;
            Encoder::new(&mut jpeg, settings.quality)
                .encode(
                    destination.buffer(),
                    target_width as u16,
                    target_height as u16,
                    ColorType::Bgra,
                )
                .map_err(|e| format!("JPEG encode failed: {e}"))?;
        }

        let frame = crate::protocol::FrameRegion {
            jpeg,
            width: target_width,
            height: target_height,
            x,
            y,
        };
        Ok(Some(frame))
    }

    /// Bounding box of pixels that differ from the previous GDI frame. Rows
    /// are compared with a fast slice equality first so an idle monitor costs
    /// far less than re-encoding the whole virtual desktop.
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
            let right = ((last + 3) / 4) as u32;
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

    /// Encodes GDI-captured frames, using hardware H.264 when the viewer asks
    /// for it, otherwise JPEG with dirty-region crops. Unchanged frames are
    /// skipped so an idle multi-monitor host does not re-encode and resend the
    /// whole virtual desktop.
    struct GdiEncoder {
        video_tx: VideoTx,
        video_encoder: Option<H264Encoder>,
        video_width: u32,
        video_height: u32,
        video_image: Option<FirImage<'static>>,
        video_announced: bool,
        last_video_setting: bool,
        video_generation: u16,
        video_started_at: Instant,
        discard_until_keyframe: bool,
        send_drop: bool,
        jpeg_last: Vec<u8>,
        jpeg_scratch: Vec<u8>,
        jpeg_resize_image: Option<FirImage<'static>>,
        jpeg_full: Option<(u32, u32, u32)>,
        jpeg_frames_since_full: u32,
        jpeg_full_at: Instant,
        source_width: u32,
        source_height: u32,
    }

    impl GdiEncoder {
        fn new(video_tx: VideoTx, settings: &LiveSettings) -> Self {
            Self {
                video_tx,
                video_encoder: None,
                video_width: 0,
                video_height: 0,
                video_image: None,
                video_announced: false,
                last_video_setting: settings.video(),
                video_generation: 0,
                video_started_at: Instant::now(),
                discard_until_keyframe: false,
                send_drop: false,
                jpeg_last: Vec::new(),
                jpeg_scratch: Vec::new(),
                jpeg_resize_image: None,
                jpeg_full: None,
                jpeg_frames_since_full: 0,
                jpeg_full_at: Instant::now() - Duration::from_secs(10),
                source_width: 0,
                source_height: 0,
            }
        }

        fn encode(
            &mut self,
            pixels: &mut [u8],
            width: u32,
            height: u32,
            settings: &Arc<LiveSettings>,
            frame_tx: &SyncSender<crate::protocol::Frame>,
            capture_ms: f32,
        ) -> Result<(), String> {
            let current = settings.get();
            if width != self.source_width || height != self.source_height {
                self.source_width = width;
                self.source_height = height;
                if self.video_encoder.is_some() {
                    self.video_encoder = None;
                    self.video_image = None;
                    self.discard_until_keyframe = false;
                    self.send_drop = false;
                    send_video_mode(&self.video_tx, false, "", 0, 0, self.video_generation);
                }
                self.video_announced = false;
                self.jpeg_last.clear();
                self.jpeg_full = None;
            }
            // GDI draws the pointer into the surface when it is not overlaid
            // locally, so the encoded frame can carry it in either mode.
            let want_video = settings.video();
            if want_video != self.last_video_setting {
                self.last_video_setting = want_video;
                self.video_announced = false;
            }
            if !want_video && self.video_encoder.is_some() {
                self.video_encoder = None;
                self.video_image = None;
                self.discard_until_keyframe = false;
                self.jpeg_last.clear();
                self.jpeg_full = None;
                send_video_mode(&self.video_tx, false, "", 0, 0, self.video_generation);
            }

            if want_video && self.video_encoder.is_none() && !self.video_announced {
                self.video_announced = true;
                // The composite virtual desktop can be much wider than one
                // display. Cap it at the same preset width used by JPEG so
                // multi-monitor H.264 stays within encoder limits and keeps
                // frame time low.
                let target_width = width.min(current.max_width as u32).max(2) & !1;
                let target_height = (((height as u64 * target_width as u64)
                    / width.max(1) as u64) as u32)
                    .max(2)
                    & !1;
                if width > 0 && height > 0 && target_width % 2 == 0 && target_height % 2 == 0 {
                    let config = H264Config::for_preset(
                        target_width,
                        target_height,
                        current.fps as u32,
                        current.quality,
                    );
                    match H264Encoder::new(config) {
                        Ok(encoder) => {
                            self.video_width = target_width;
                            self.video_height = target_height;
                            self.video_image =
                                if target_width != width || target_height != height {
                                    Some(FirImage::new(
                                        target_width,
                                        target_height,
                                        PixelType::U8x4,
                                    ))
                                } else {
                                    None
                                };
                            let codec = if target_height > 720 {
                                "avc1.42E028"
                            } else {
                                "avc1.42E01F"
                            };
                            self.video_generation = self.video_generation.wrapping_add(1);
                            send_video_mode(
                                &self.video_tx,
                                true,
                                codec,
                                self.video_width,
                                self.video_height,
                                self.video_generation,
                            );
                            settings.note(format!("video encoder: {}", encoder.backend_name()));
                            self.video_encoder = Some(encoder);
                            self.video_started_at = Instant::now();
                            self.jpeg_last.clear();
                            self.jpeg_full = None;
                        }
                        Err(err) => {
                            self.video_image = None;
                            settings.note(format!("video encoder unavailable: {err}"));
                            send_video_mode(
                                &self.video_tx,
                                false,
                                "",
                                0,
                                0,
                                self.video_generation,
                            );
                        }
                    }
                } else {
                    settings.note("video encoder disabled: odd display size");
                    send_video_mode(&self.video_tx, false, "", 0, 0, self.video_generation);
                }
            }

            if self.video_encoder.is_some() {
                let force = self.send_drop || settings.take_keyframe();
                if self.send_drop {
                    self.discard_until_keyframe = true;
                }
                self.send_drop = false;
                let encode_started = Instant::now();
                let mut encoder_failed = false;
                let encoded_result = if self.video_width == width && self.video_height == height {
                    self.video_encoder
                        .as_mut()
                        .map(|encoder| encoder.encode(&*pixels, force))
                } else if let Some(image) = self.video_image.as_mut() {
                    let prepared = FirImage::from_slice_u8(
                        width,
                        height,
                        &mut *pixels,
                        PixelType::U8x4,
                    )
                    .map_err(|err| format!("Could not prepare the video frame: {err}"))
                    .and_then(|source| {
                        let options = ResizeOptions {
                            algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
                            mul_div_alpha: false,
                            ..ResizeOptions::default()
                        };
                        Resizer::new()
                            .resize(&source, image, Some(&options))
                            .map_err(|err| format!("Could not resize the video frame: {err}"))
                    });
                    match prepared {
                        Ok(()) => self
                            .video_encoder
                            .as_mut()
                            .map(|encoder| encoder.encode(image.buffer(), force)),
                        Err(err) => Some(Err(err)),
                    }
                } else {
                    Some(Err("The video resize buffer is missing".to_string()))
                };
                if let Some(result) = encoded_result {
                    match result {
                        Ok(encoded) => {
                            if encoded.is_empty()
                                && self.video_started_at.elapsed() >= Duration::from_secs(5)
                            {
                                settings.note(
                                    "video encoder produced no frames; falling back to JPEG"
                                        .to_string(),
                                );
                                encoder_failed = true;
                            } else {
                                for item in encoded {
                                    if self.discard_until_keyframe {
                                        if item.keyframe {
                                            self.discard_until_keyframe = false;
                                        } else {
                                            settings.note_video_discard();
                                            continue;
                                        }
                                    }
                                    if !push_video_frame(
                                        frame_tx,
                                        settings,
                                        item,
                                        self.video_width,
                                        self.video_height,
                                        width,
                                        height,
                                        self.video_generation,
                                    ) {
                                        settings.note_video_drop();
                                        self.send_drop = true;
                                        self.discard_until_keyframe = true;
                                    }
                                }
                                settings.set_timings(
                                    capture_ms,
                                    encode_started.elapsed().as_secs_f32() * 1000.0,
                                );
                            }
                        }
                        Err(err) => {
                            settings.note(format!("video encoder stopped: {err}"));
                            encoder_failed = true;
                        }
                    }
                }
                if encoder_failed {
                    self.video_encoder = None;
                    self.video_image = None;
                    self.discard_until_keyframe = false;
                    self.jpeg_last.clear();
                    self.jpeg_full = None;
                    self.send_drop = true;
                    send_video_mode(&self.video_tx, false, "", 0, 0, self.video_generation);
                } else {
                    if let Some(encoder) = self.video_encoder.as_ref() {
                        settings.set_video_pts_regressions(encoder.pts_regressions());
                        let (inputs, refused) = encoder.input_stats();
                        settings.set_video_input_stats(inputs, refused);
                    }
                    return Ok(());
                }
            }

            let target_width = width.min(current.max_width as u32).max(1);
            let full_needed = !settings.partial()
                || self.jpeg_last.len() != pixels.len()
                || self.jpeg_full != Some((width, height, target_width))
                || self.jpeg_frames_since_full >= 150
                || self.jpeg_full_at.elapsed() >= Duration::from_secs(5);
            if !full_needed {
                let Some((x, y, w, h)) =
                    changed_bbox(&self.jpeg_last, &*pixels, width, height)
                else {
                    return Ok(());
                };
                let screen_area = width as u64 * height as u64;
                if (w as u64 * h as u64) * 100 <= screen_area * 60 {
                    let encode_started = Instant::now();
                    if let Some(region) = encode_region(
                        &*pixels,
                        width,
                        height,
                        (x, y, w, h),
                        current,
                        &mut self.jpeg_scratch,
                    )? {
                        let frame = crate::protocol::Frame {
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
                            pts_ms: 0,
                            video_generation: 0,
                        };
                        let _ = frame_tx.try_send(frame);
                        self.jpeg_last.clear();
                        self.jpeg_last.extend_from_slice(&*pixels);
                        self.jpeg_frames_since_full += 1;
                        settings.set_timings(
                            capture_ms,
                            encode_started.elapsed().as_secs_f32() * 1000.0,
                        );
                        return Ok(());
                    }
                }
            }

            let encode_started = Instant::now();
            encode_bgra(
                pixels,
                width,
                height,
                current,
                frame_tx,
                &mut self.jpeg_resize_image,
            )?;
            self.jpeg_last.clear();
            self.jpeg_last.extend_from_slice(&*pixels);
            self.jpeg_full = Some((width, height, target_width));
            self.jpeg_frames_since_full = 0;
            self.jpeg_full_at = Instant::now();
            settings.set_timings(
                capture_ms,
                encode_started.elapsed().as_secs_f32() * 1000.0,
            );
            Ok(())
        }
    }

    /// BitBlt fallback for desktops where Windows Graphics Capture cannot start
    /// (older builds, some VMs, and some remote sessions).
    fn start_gdi(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        frame_tx: SyncSender<crate::protocol::Frame>,
        error: Arc<Mutex<Option<String>>>,
        stop: Arc<AtomicBool>,
        video_tx: VideoTx,
    ) -> Result<JoinHandle<()>, String> {
        // Capture one frame up front so an unsupported desktop is reported now,
        // not after the session claims to have started.
        let _ = capture_gdi_frame(monitor, settings.draw_cursor())?;
        let monitor = monitor.clone();
        std::thread::Builder::new()
            .name("rdesk-gdi-capture".to_string())
            .spawn(move || {
                keep_display_awake();
                let mut surface = match GdiSurface::new(
                    monitor.width.max(1) as i32,
                    monitor.height.max(1) as i32,
                ) {
                    Ok(surface) => surface,
                    Err(err) => {
                        if let Ok(mut slot) = error.lock() {
                            *slot = Some(err);
                        }
                        return;
                    }
                };
                let mut last = Instant::now() - Duration::from_secs(1);
                let mut cached_monitor = monitor.clone();
                let mut geometry_at = Instant::now() - Duration::from_secs(2);
                let mut encoder = GdiEncoder::new(video_tx, &settings);
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let current = settings.get();
                    let interval =
                        Duration::from_millis(1000 / current.fps.max(5) as u64);
                    if last.elapsed() < interval {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    last = Instant::now();
                    let capture_started = Instant::now();
                    // Display modes change rarely; enumerating the monitors on
                    // every frame adds jitter.
                    if geometry_at.elapsed() >= Duration::from_millis(500) {
                        geometry_at = Instant::now();
                        cached_monitor = refresh_selected_monitor(&monitor);
                    }
                    if let Err(err) = surface.ensure_size(
                        cached_monitor.width.max(1) as i32,
                        cached_monitor.height.max(1) as i32,
                    ) {
                        if let Ok(mut slot) = error.lock() {
                            *slot = Some(err);
                        }
                        break;
                    }
                    let shape = match surface.capture(&cached_monitor, settings.draw_cursor()) {
                        Ok(shape) => shape,
                        Err(err) => {
                            if let Ok(mut slot) = error.lock() {
                                *slot = Some(err);
                            }
                            break;
                        }
                    };
                    settings.set_cursor_shape(shape);
                    let capture_ms = capture_started.elapsed().as_secs_f32() * 1000.0;
                    let width = surface.width as u32;
                    let height = surface.height as u32;
                    if let Err(err) = encoder.encode(
                        surface.pixels_mut(),
                        width,
                        height,
                        &settings,
                        &frame_tx,
                        capture_ms,
                    ) {
                        if let Ok(mut slot) = error.lock() {
                            *slot = Some(err);
                        }
                        break;
                    }
                }
                allow_display_sleep();
            })
            .map_err(|e| format!("Could not start the GDI capture thread: {e}"))
    }

    /// DXGI Desktop Duplication backend for the service. It works from a
    /// SYSTEM session (unlike WGC) and gives GPU-composited frames without a
    /// GDI readback.
    fn start_dxgi(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        frame_tx: SyncSender<crate::protocol::Frame>,
        _error: Arc<Mutex<Option<String>>>,
        stop: Arc<AtomicBool>,
        video_tx: VideoTx,
    ) -> Result<(JoinHandle<()>, Arc<AtomicBool>), String> {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        let monitor = monitor.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_thread = alive.clone();
        let thread = std::thread::Builder::new()
            .name("rdesk-dxgi-capture".to_string())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                let session = match dxgi_open(&monitor) {
                    Ok(session) => session,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        alive_thread.store(false, Ordering::Relaxed);
                        return;
                    }
                };
                settings.note("capture backend: DXGI");
                // DXGI only delivers a frame when the desktop changes, and an
                // idle VM can wait forever for the first one. Seed the viewer
                // with one GDI frame so the session is visible immediately.
                if let Ok((mut seed, shape)) =
                    capture_gdi_frame(&monitor, settings.draw_cursor())
                {
                    if !settings.draw_cursor() {
                        settings.set_cursor_shape(shape);
                    }
                    let current = settings.get();
                    let mut resize_image = None;
                    let _ = encode_bgra(
                        &seed,
                        monitor.width,
                        monitor.height,
                        current,
                        &frame_tx,
                        &mut resize_image,
                    );
                }
                let _ = ready_tx.send(Ok(()));
                let loop_settings = settings.clone();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    dxgi_loop(
                        session,
                        monitor,
                        loop_settings,
                        frame_tx,
                        stop,
                        video_tx,
                    );
                }));
                if outcome.is_err() {
                    // A panic in the capture thread used to leave `alive` set,
                    // so the supervisor never fell back and the remote image
                    // stayed frozen until the session was reconnected.
                    settings.note(
                        "capture backend: DXGI capture aborted unexpectedly; switching backends"
                            .to_string(),
                    );
                }
                alive_thread.store(false, Ordering::Relaxed);
            })
            .map_err(|err| format!("Could not start the DXGI capture thread: {err}"))?;

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok((thread, alive)),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => Err("DXGI capture did not initialize in time".to_string()),
        }
    }

    struct DxgiSession {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        duplication: IDXGIOutputDuplication,
        staging: Option<ID3D11Texture2D>,
        staging_size: (u32, u32),
        scratch: Vec<u8>,
        crop_scratch: Vec<u8>,
    }

    fn dxgi_open(monitor: &Monitor) -> Result<DxgiSession, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|err| format!("D3D11CreateDevice failed: {err}"))?;
        }
        let device = device.ok_or_else(|| "D3D11 device was not created".to_string())?;
        let context = context.ok_or_else(|| "D3D11 context was not created".to_string())?;

        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|err| format!("Could not get the DXGI device: {err}"))?;
        let adapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|err| format!("Could not get the DXGI adapter: {err}"))?;

        let mut chosen: Option<IDXGIOutput> = None;
        let mut index = 0u32;
        loop {
            let output = match unsafe { adapter.EnumOutputs(index) } {
                Ok(output) => output,
                Err(_) => break,
            };
            let desc = unsafe { output.GetDesc() }
                .map_err(|err| format!("Could not read a DXGI output: {err}"))?;
            let name = String::from_utf16_lossy(
                &desc
                    .DeviceName
                    .iter()
                    .take_while(|ch| **ch != 0)
                    .copied()
                    .collect::<Vec<_>>(),
            );
            if name == monitor.name {
                chosen = Some(output);
                break;
            }
            if index as usize == monitor.index {
                chosen = Some(output);
            }
            index += 1;
        }
        let output = chosen.ok_or_else(|| "No DXGI output matches the selected display".to_string())?;
        let output1: IDXGIOutput1 = output
            .cast()
            .map_err(|err| format!("Could not get IDXGIOutput1: {err}"))?;
        let duplication = unsafe { output1.DuplicateOutput(&device) }
            .map_err(|err| format!("DuplicateOutput failed: {err}"))?;

        Ok(DxgiSession {
            device,
            context,
            duplication,
            staging: None,
            staging_size: (0, 0),
            scratch: Vec::new(),
            crop_scratch: Vec::new(),
        })
    }

    const DIRTY_TILE: u32 = 64;
    const MAX_CROPS: usize = 12;

    struct DirtyRegion {
        rects: Vec<(u32, u32, u32, u32)>,
        area: u64,
        bbox: (u32, u32, u32, u32),
        raw_count: usize,
    }

    /// Dirty and moved rectangles, coalesced on a coarse grid so a frame with
    /// many scattered changes still becomes a handful of crops. `None` means
    /// the desktop pixels did not change.
    fn dxgi_dirty_region(
        duplication: &IDXGIOutputDuplication,
        width: u32,
        height: u32,
        total_metadata: u32,
    ) -> Option<DirtyRegion> {
        let mut raw: Vec<(i32, i32, i32, i32)> = Vec::new();
        let mut push = |left: i32, top: i32, right: i32, bottom: i32| {
            let left = left.max(0);
            let top = top.max(0);
            let right = right.min(width as i32);
            let bottom = bottom.min(height as i32);
            if right > left && bottom > top {
                raw.push((left, top, right, bottom));
            }
        };

        let rect_size = std::mem::size_of::<RECT>() as u32;
        let mut bytes = 0u32;
        unsafe {
            let _ = duplication.GetFrameDirtyRects(0, std::ptr::null_mut(), &mut bytes);
        }
        if bytes == 0 {
            // Some drivers do not report the required size for a zero-length
            // request. The frame metadata size is a safe upper bound.
            bytes = total_metadata;
        }
        if bytes >= rect_size {
            let count = (bytes / rect_size) as usize;
            let mut rects = vec![RECT::default(); count];
            let mut needed = 0u32;
            if unsafe {
                duplication.GetFrameDirtyRects(bytes, rects.as_mut_ptr(), &mut needed)
            }
            .is_ok()
            {
                let count = if needed >= rect_size {
                    (needed / rect_size) as usize
                } else {
                    count
                };
                for rect in rects.iter().take(count) {
                    push(rect.left, rect.top, rect.right, rect.bottom);
                }
            }
        }

        let move_size = std::mem::size_of::<DXGI_OUTDUPL_MOVE_RECT>() as u32;
        let mut bytes = 0u32;
        unsafe {
            let _ = duplication.GetFrameMoveRects(0, std::ptr::null_mut(), &mut bytes);
        }
        if bytes == 0 {
            bytes = total_metadata;
        }
        if bytes >= move_size {
            let count = (bytes / move_size) as usize;
            let mut rects = vec![DXGI_OUTDUPL_MOVE_RECT::default(); count];
            let mut needed = 0u32;
            if unsafe {
                duplication.GetFrameMoveRects(bytes, rects.as_mut_ptr(), &mut needed)
            }
            .is_ok()
            {
                let count = if needed >= move_size {
                    (needed / move_size) as usize
                } else {
                    count
                };
                for rect in rects.iter().take(count) {
                    let destination = rect.DestinationRect;
                    push(
                        destination.left,
                        destination.top,
                        destination.right,
                        destination.bottom,
                    );
                }
            }
        }
        drop(push);

        if raw.is_empty() || width == 0 || height == 0 {
            return None;
        }

        let cols = width.div_ceil(DIRTY_TILE) as usize;
        let rows = height.div_ceil(DIRTY_TILE) as usize;
        let mut marked = vec![false; cols * rows];
        for (left, top, right, bottom) in &raw {
            let c0 = (*left as u32 / DIRTY_TILE) as usize;
            let c1 = ((*right - 1) as u32 / DIRTY_TILE) as usize;
            let r0 = (*top as u32 / DIRTY_TILE) as usize;
            let r1 = ((*bottom - 1) as u32 / DIRTY_TILE) as usize;
            for row in r0..=r1 {
                for col in c0..=c1 {
                    marked[row * cols + col] = true;
                }
            }
        }

        // Build horizontal runs per row, then extend runs that stay identical
        // into a single rectangle.
        let mut merged: Vec<(usize, usize, usize, usize)> = Vec::new();
        let mut active: Vec<(usize, usize, usize)> = Vec::new();
        for row in 0..rows {
            let mut runs = Vec::new();
            let mut col = 0;
            while col < cols {
                if !marked[row * cols + col] {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < cols && marked[row * cols + col] {
                    col += 1;
                }
                runs.push((start, col));
            }
            let mut next_active = Vec::new();
            for (start, end) in runs {
                if let Some(pos) = active
                    .iter()
                    .position(|(s, e, _)| *s == start && *e == end)
                {
                    let (_, _, start_row) = active.remove(pos);
                    next_active.push((start, end, start_row));
                } else {
                    next_active.push((start, end, row));
                }
            }
            for (start, end, start_row) in active.drain(..) {
                merged.push((start, end, start_row, row));
            }
            active = next_active;
        }
        for (start, end, start_row) in active.drain(..) {
            merged.push((start, end, start_row, rows));
        }

        let rects: Vec<(u32, u32, u32, u32)> = merged
            .into_iter()
            .map(|(start, end, start_row, end_row)| {
                let x = (start as u32 * DIRTY_TILE).min(width);
                let y = (start_row as u32 * DIRTY_TILE).min(height);
                let x2 = (end as u32 * DIRTY_TILE).min(width);
                let y2 = (end_row as u32 * DIRTY_TILE).min(height);
                (x, y, x2 - x, y2 - y)
            })
            .filter(|(_, _, w, h)| *w > 0 && *h > 0)
            .collect();
        if rects.is_empty() {
            return None;
        }

        let area = rects
            .iter()
            .map(|(_, _, w, h)| *w as u64 * *h as u64)
            .sum();
        let bbox = rects.iter().fold(
            (u32::MAX, u32::MAX, 0, 0),
            |(left, top, right, bottom), (x, y, w, h)| {
                (
                    left.min(*x),
                    top.min(*y),
                    right.max(x + w),
                    bottom.max(y + h),
                )
            },
        );
        Some(DirtyRegion {
            rects,
            area,
            bbox: (bbox.0, bbox.1, bbox.2 - bbox.0, bbox.3 - bbox.1),
            raw_count: raw.len(),
        })
    }

    /// Sampled BGRA comparison for the capture watchdog. Small changes such as
    /// a text caret stay below the threshold; a moved window or a new page does
    /// not.
    fn frames_differ(before: &[u8], after: &[u8]) -> bool {
        let len = before.len().min(after.len());
        let mut changed = 0u32;
        let mut offset = 0usize;
        while offset + 3 < len {
            let dr = (before[offset] as i32 - after[offset] as i32).abs();
            let dg = (before[offset + 1] as i32 - after[offset + 1] as i32).abs();
            let db = (before[offset + 2] as i32 - after[offset + 2] as i32).abs();
            if dr > 2 || dg > 2 || db > 2 {
                changed += 1;
                if changed >= 32 {
                    return true;
                }
            }
            offset += 16;
        }
        false
    }

    fn dxgi_loop(
        mut session: DxgiSession,
        monitor: Monitor,
        settings: Arc<LiveSettings>,
        frame_tx: SyncSender<crate::protocol::Frame>,
        stop: Arc<AtomicBool>,
        video_tx: VideoTx,
    ) {
        let mut last = Instant::now() - Duration::from_secs(1);
        let mut last_full: Option<(u32, u32, u32)> = None;
        let mut frames_since_full = 0u32;
        let mut last_full_at = Instant::now() - Duration::from_secs(10);
        let mut last_report = Instant::now() - Duration::from_secs(10);
        let mut video_encoder: Option<H264Encoder> = None;
        let mut video_width = 0u32;
        let mut video_height = 0u32;
        let mut video_image: Option<FirImage<'static>> = None;
        let mut jpeg_resize_image: Option<FirImage<'static>> = None;
        let mut video_announced = false;
        let mut last_video_setting = settings.video();
        let mut send_drop = false;
        let mut video_needs_flush = false;
        let mut discard_until_keyframe = false;
        let mut last_video_at = Instant::now() - Duration::from_secs(1);
        let mut video_generation: u16 = 0;
        // Watchdog state. A duplication can quietly stop presenting frames
        // without returning DXGI_ERROR_ACCESS_LOST, which froze the remote
        // image until the viewer reconnected.
        let mut last_acquired = Instant::now();
        let mut last_present = Instant::now() - Duration::from_secs(10);
        let mut last_encoder_output = Instant::now() - Duration::from_secs(10);
        let mut last_stall_probe = Instant::now() - Duration::from_secs(60);
        let mut watchdog = GdiSurface::new(
            monitor.width.max(1) as i32,
            monitor.height.max(1) as i32,
        )
        .ok();
        while !stop.load(Ordering::Relaxed) {
            let current = settings.get();
            let want_video = settings.video() && !settings.draw_cursor();
            if want_video != last_video_setting {
                last_video_setting = want_video;
                video_announced = false;
            }
            if !want_video && video_encoder.is_some() {
                video_encoder = None;
                discard_until_keyframe = false;
                send_video_mode(&video_tx, false, "", 0, 0, video_generation);
            }
            // A duplication can stop presenting without returning an error
            // (display power-off, a driver reset, or a stale fullscreen swap
            // chain). Compare a GDI snapshot with the last captured frame and
            // restart the pipeline when the desktop really changed.
            if last_acquired.elapsed() >= Duration::from_secs(2)
                && last_stall_probe.elapsed() >= Duration::from_secs(2)
            {
                last_stall_probe = Instant::now();
                if let Some(surface) = watchdog.as_mut() {
                    let size_ok = surface
                        .ensure_size(
                            monitor.width.max(1) as i32,
                            monitor.height.max(1) as i32,
                        )
                        .is_ok();
                    if size_ok {
                        match surface.capture(&monitor, false) {
                            Ok(_) => {
                                let probe = surface.pixels();
                                if probe.len() == session.scratch.len()
                                    && !session.scratch.is_empty()
                                    && frames_differ(probe, &session.scratch)
                                {
                                    settings.note(
                                        "capture backend: DXGI stopped presenting while the \
                                         desktop changed; restarting capture"
                                            .to_string(),
                                    );
                                    break;
                                }
                            }
                            Err(err) => settings.note(format!(
                                "capture backend: GDI watchdog failed ({err})"
                            )),
                        }
                    }
                }
            }
            // A hardware encoder can stop returning samples after a driver
            // reset. When the desktop is presenting but no access unit came
            // out, rebuild the encoder instead of leaving the image frozen.
            if video_encoder.is_some()
                && last_present.elapsed() < Duration::from_secs(2)
                && last_encoder_output.elapsed() >= Duration::from_secs(5)
            {
                settings.note(
                    "video encoder: no frames for 5 s while the desktop presented; rebuilding"
                        .to_string(),
                );
                video_encoder = None;
                video_image = None;
                video_needs_flush = false;
                discard_until_keyframe = false;
                video_announced = false;
                send_video_mode(&video_tx, false, "", 0, 0, video_generation);
            }
            let interval = Duration::from_millis(1000 / current.fps.max(5) as u64);
            if last.elapsed() < interval {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }

            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            match unsafe {
                session
                    .duplication
                    .AcquireNextFrame(50, &mut info, &mut resource)
            } {
                Ok(()) => {
                    last_acquired = Instant::now();
                    if info.LastPresentTime != 0 {
                        last_present = Instant::now();
                    }
                }
                Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    if let Some(encoder) = video_encoder.as_mut() {
                        let mut pending = encoder.poll().unwrap_or_default();
                        if pending.is_empty() && video_needs_flush {
                            // Hardware encoders hold one frame. Feed a duplicate
                            // of the last frame so an idle desktop still gets it.
                            video_needs_flush = false;
                            if let Ok(extra) = encoder.encode(&session.scratch, false) {
                                pending.extend(extra);
                            }
                        }
                        for item in pending {
                            if discard_until_keyframe {
                                if item.keyframe {
                                    discard_until_keyframe = false;
                                } else {
                                    settings.note_video_discard();
                                    continue;
                                }
                            }
                            last_encoder_output = Instant::now();
                            if !push_video_frame(
                                &frame_tx,
                                &settings,
                                item,
                                video_width,
                                video_height,
                                video_width,
                                video_height,
                                video_generation,
                            ) {
                                settings.note_video_drop();
                                send_drop = true;
                                discard_until_keyframe = true;
                            }
                        }
                    }
                    continue;
                }
                Err(err) if err.code() == DXGI_ERROR_ACCESS_LOST => {
                    settings.note("capture backend: DXGI access lost (desktop switched)");
                    break;
                }
                Err(err) => {
                    settings.note(format!("capture backend: DXGI failed ({err})"));
                    break;
                }
            }

            let Some(resource) = resource else {
                if let Some(encoder) = video_encoder.as_mut() {
                    if let Ok(pending) = encoder.poll() {
                        for item in pending {
                            if discard_until_keyframe {
                                if item.keyframe {
                                    discard_until_keyframe = false;
                                } else {
                                    settings.note_video_discard();
                                    continue;
                                }
                            }
                            last_encoder_output = Instant::now();
                            if !push_video_frame(
                                &frame_tx,
                                &settings,
                                item,
                                video_width,
                                video_height,
                                video_width,
                                video_height,
                                video_generation,
                            ) {
                                settings.note_video_drop();
                                send_drop = true;
                                discard_until_keyframe = true;
                            }
                        }
                    }
                }
                let _ = unsafe { session.duplication.ReleaseFrame() };
                continue;
            };
            let texture: ID3D11Texture2D = match resource.cast() {
                Ok(texture) => texture,
                Err(err) => {
                    settings.note(format!("capture backend: DXGI texture failed ({err})"));
                    let _ = unsafe { session.duplication.ReleaseFrame() };
                    break;
                }
            };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut desc) };
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                settings.note("capture backend: DXGI unsupported pixel format");
                let _ = unsafe { session.duplication.ReleaseFrame() };
                break;
            }

            if want_video && video_encoder.is_none() && !video_announced {
                video_announced = true;
                let target_width = desc.Width.max(2) & !1;
                let target_height =
                    (((desc.Height as u64 * target_width as u64) / desc.Width as u64) as u32).max(2)
                        & !1;
                if target_width % 2 == 0 && target_height % 2 == 0 {
                    let config = H264Config::for_preset(
                        target_width,
                        target_height,
                        current.fps as u32,
                        current.quality,
                    );
                    match H264Encoder::new(config) {
                        Ok(encoder) => {
                            video_width = target_width;
                            video_height = target_height;
                            video_image = if video_width != desc.Width || video_height != desc.Height
                            {
                                Some(FirImage::new(
                                    video_width,
                                    video_height,
                                    PixelType::U8x4,
                                ))
                            } else {
                                None
                            };
                            let codec = if video_height > 720 {
                                "avc1.42E028"
                            } else {
                                "avc1.42E01F"
                            };
                            video_generation = video_generation.wrapping_add(1);
                            send_video_mode(
                                &video_tx,
                                true,
                                codec,
                                video_width,
                                video_height,
                                video_generation,
                            );
                            settings.note(format!("video encoder: {}", encoder.backend_name()));
                            video_encoder = Some(encoder);
                        }
                        Err(err) => {
                            video_image = None;
                            settings.note(format!("video encoder unavailable: {err}"));
                            send_video_mode(&video_tx, false, "", 0, 0, video_generation);
                        }
                    }
                } else {
                    settings.note("video encoder disabled: odd display size");
                    send_video_mode(&video_tx, false, "", 0, 0, video_generation);
                }
            }

            // Dirty rectangles are only valid while the frame is acquired.
            let dirty = dxgi_dirty_region(
                &session.duplication,
                desc.Width,
                desc.Height,
                info.TotalMetadataBufferSize,
            );

            // A full frame seeds the viewer's canvas and re-syncs it after a
            // preset change, a resolution change, or a long partial run. If the
            // desktop presented nothing but no dirty rectangle is reported, a
            // full frame is the only safe fallback.
            let target_width = desc.Width.min(current.max_width as u32).max(1);
            let full_needed = !settings.partial()
                || last_full != Some((desc.Width, desc.Height, target_width))
                || frames_since_full >= 150
                || last_full_at.elapsed() >= Duration::from_secs(5)
                || (info.LastPresentTime != 0 && dirty.is_none());
            // A scene change after an idle period is expensive to code as a
            // P-frame. Require both a nearly full-frame change and a pause
            // since the previous video frame so continuous scrolling does not
            // turn every frame into a keyframe.
            let big_change = dirty
                .as_ref()
                .map(|region| {
                    region.area * 100
                        >= desc.Width as u64 * desc.Height as u64 * 85
                })
                .unwrap_or(false)
                && last_video_at.elapsed() >= Duration::from_millis(300);
            let route_reason = if !settings.partial() {
                "partial-off"
            } else if last_full != Some((desc.Width, desc.Height, target_width)) {
                "seed"
            } else if frames_since_full >= 150
                || last_full_at.elapsed() >= Duration::from_secs(5)
            {
                "refresh"
            } else if dirty.is_none() {
                "no-dirty"
            } else {
                "dirty"
            };
            if dirty.is_none() && !full_needed && last_full.is_some() {
                if let Some(encoder) = video_encoder.as_mut() {
                    let mut pending = encoder.poll().unwrap_or_default();
                    if pending.is_empty() && video_needs_flush {
                        video_needs_flush = false;
                        if let Ok(extra) = encoder.encode(&session.scratch, false) {
                            pending.extend(extra);
                        }
                    }
                    for item in pending {
                        if discard_until_keyframe {
                            if item.keyframe {
                                discard_until_keyframe = false;
                            } else {
                                settings.note_video_discard();
                                continue;
                            }
                        }
                        last_encoder_output = Instant::now();
                        if !push_video_frame(
                            &frame_tx,
                            &settings,
                            item,
                            video_width,
                            video_height,
                            desc.Width,
                            desc.Height,
                            video_generation,
                        ) {
                            settings.note_video_drop();
                            send_drop = true;
                            discard_until_keyframe = true;
                        }
                    }
                }
                // Only the pointer moved; the viewer draws it locally.
                if !settings.draw_cursor() {
                    settings.set_cursor_shape(current_cursor_shape());
                }
                let _ = unsafe { session.duplication.ReleaseFrame() };
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }

            if session.staging.is_none() || session.staging_size != (desc.Width, desc.Height) {
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut staging: Option<ID3D11Texture2D> = None;
                if let Err(err) = unsafe {
                    session
                        .device
                        .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                } {
                    settings.note(format!("capture backend: DXGI staging failed ({err})"));
                    let _ = unsafe { session.duplication.ReleaseFrame() };
                    break;
                }
                session.staging = staging;
                session.staging_size = (desc.Width, desc.Height);
            }
            let Some(staging) = session.staging.clone() else {
                let _ = unsafe { session.duplication.ReleaseFrame() };
                continue;
            };

            let capture_started = Instant::now();
            let staging_resource: ID3D11Resource = match staging.cast() {
                Ok(resource) => resource,
                Err(err) => {
                    settings.note(format!("capture backend: DXGI staging cast failed ({err})"));
                    let _ = unsafe { session.duplication.ReleaseFrame() };
                    break;
                }
            };
            let texture_resource: ID3D11Resource = match texture.cast() {
                Ok(resource) => resource,
                Err(err) => {
                    settings.note(format!("capture backend: DXGI texture cast failed ({err})"));
                    let _ = unsafe { session.duplication.ReleaseFrame() };
                    break;
                }
            };
            unsafe { session.context.CopyResource(&staging_resource, &texture_resource) };
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if let Err(err) = unsafe {
                session
                    .context
                    .Map(&staging_resource, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            } {
                settings.note(format!("capture backend: DXGI map failed ({err})"));
                let _ = unsafe { session.duplication.ReleaseFrame() };
                break;
            }

            let row_pitch = mapped.RowPitch as usize;
            let width_bytes = desc.Width as usize * 4;
            let height = desc.Height as usize;
            session.scratch.resize(width_bytes * height, 0);
            unsafe {
                for row in 0..height {
                    let source = (mapped.pData as *const u8).add(row * row_pitch);
                    let target = session.scratch.as_mut_ptr().add(row * width_bytes);
                    std::ptr::copy_nonoverlapping(source, target, width_bytes);
                }
                session.context.Unmap(&staging_resource, 0);
            }
            let _ = unsafe { session.duplication.ReleaseFrame() };

            let capture_ms = capture_started.elapsed().as_secs_f32() * 1000.0;
            if !settings.draw_cursor() {
                settings.set_cursor_shape(current_cursor_shape());
            }

            if video_encoder.is_some() {
                let force = send_drop || settings.take_keyframe() || big_change;
                // Only a frame the host actually dropped requires holding back
                // deltas. A deliberate keyframe request (viewer restart, scene
                // change) keeps a valid reference chain, so forwarding the
                // deltas until the IDR avoids starving the viewer to a few
                // keyframes per second.
                if send_drop {
                    discard_until_keyframe = true;
                }
                send_drop = false;
                let encode_started = Instant::now();
                let mut encoder_failed = false;
                let encoded_result = if video_width == desc.Width && video_height == desc.Height {
                    video_encoder
                        .as_mut()
                        .map(|encoder| encoder.encode(&session.scratch, force))
                } else if let Some(image) = video_image.as_mut() {
                    let prepared = FirImage::from_slice_u8(
                        desc.Width,
                        desc.Height,
                        &mut session.scratch,
                        PixelType::U8x4,
                    )
                    .map_err(|err| format!("Could not prepare the video frame: {err}"))
                    .and_then(|source| {
                        let options = ResizeOptions {
                            algorithm: ResizeAlg::Convolution(FilterType::Bilinear),
                            mul_div_alpha: false,
                            ..ResizeOptions::default()
                        };
                        Resizer::new()
                            .resize(&source, image, Some(&options))
                            .map_err(|err| format!("Could not resize the video frame: {err}"))
                    });
                    match prepared {
                        Ok(()) => video_encoder
                            .as_mut()
                            .map(|encoder| encoder.encode(image.buffer(), force)),
                        Err(err) => Some(Err(err)),
                    }
                } else {
                    Some(Err("The video resize buffer is missing".to_string()))
                };
                if let Some(result) = encoded_result {
                    match result {
                        Ok(encoded) => {
                            video_needs_flush = encoded.is_empty();
                            for item in encoded {
                                if discard_until_keyframe {
                                    if item.keyframe {
                                        discard_until_keyframe = false;
                                    } else {
                                        settings.note_video_discard();
                                        continue;
                                    }
                                }
                                last_encoder_output = Instant::now();
                                if !push_video_frame(
                                    &frame_tx,
                                    &settings,
                                    item,
                                    video_width,
                                    video_height,
                                    desc.Width,
                                    desc.Height,
                                    video_generation,
                                ) {
                                    settings.note_video_drop();
                                    send_drop = true;
                                    discard_until_keyframe = true;
                                }
                            }
                            settings.set_timings(
                                capture_ms,
                                encode_started.elapsed().as_secs_f32() * 1000.0,
                            );
                        }
                        Err(err) => {
                            settings.note(format!("video encoder stopped: {err}"));
                            encoder_failed = true;
                        }
                    }
                }
                if encoder_failed {
                    video_encoder = None;
                    video_image = None;
                    video_needs_flush = false;
                    discard_until_keyframe = false;
                    send_video_mode(&video_tx, false, "", 0, 0, video_generation);
                    send_drop = true;
                } else if let Some(encoder) = video_encoder.as_ref() {
                    settings.set_video_pts_regressions(encoder.pts_regressions());
                    let (inputs, refused) = encoder.input_stats();
                    settings.set_video_input_stats(inputs, refused);
                }
                last_video_at = Instant::now();
                last = Instant::now();
                continue;
            }

            let mut encoded_partial = false;
            if !full_needed {
                if let Some(dirty) = dirty.as_ref() {
                    let screen = desc.Width as u64 * desc.Height as u64;
                    if dirty.area * 100 <= screen * 60 {
                        // Too many crops costs more in JPEG headers than it
                        // saves, so collapse to the shared bounding box.
                        let crops: Vec<(u32, u32, u32, u32)> = if dirty.rects.len() > MAX_CROPS {
                            let (x, y, w, h) = dirty.bbox;
                            if w as u64 * h as u64 * 100 > screen * 60 {
                                Vec::new()
                            } else {
                                vec![(x, y, w, h)]
                            }
                        } else {
                            dirty.rects.clone()
                        };
                        if !crops.is_empty() {
                            let encode_started = Instant::now();
                            let mut regions = Vec::with_capacity(crops.len());
                            for (x, y, w, h) in crops {
                                match encode_region(
                                    &session.scratch,
                                    desc.Width,
                                    desc.Height,
                                    (x, y, w, h),
                                    current,
                                    &mut session.crop_scratch,
                                ) {
                                    Ok(Some(region)) => regions.push(region),
                                    Ok(None) => {}
                                    Err(err) => {
                                        settings.note(format!(
                                            "capture backend: DXGI region encode failed ({err})"
                                        ));
                                        break;
                                    }
                                }
                            }
                            if !regions.is_empty() {
                                let frame = if regions.len() == 1 {
                                    let region = regions.pop().unwrap();
                                    crate::protocol::Frame {
                                        jpeg: region.jpeg,
                                        regions: Vec::new(),
                                        width: region.width,
                                        height: region.height,
                                        x: region.x,
                                        y: region.y,
                                        screen_width: desc.Width,
                                        screen_height: desc.Height,
                                        partial: true,
                                        video: false,
                                        keyframe: false,
                                        pts_ms: 0,
                                        video_generation: 0,
                                    }
                                } else {
                                    crate::protocol::Frame {
                                        jpeg: Vec::new(),
                                        regions,
                                        width: 0,
                                        height: 0,
                                        x: 0,
                                        y: 0,
                                        screen_width: desc.Width,
                                        screen_height: desc.Height,
                                        partial: true,
                                        video: false,
                                        keyframe: false,
                                        pts_ms: 0,
                                        video_generation: 0,
                                    }
                                };
                                let _ = frame_tx.try_send(frame);
                                settings.set_timings(
                                    capture_ms,
                                    encode_started.elapsed().as_secs_f32() * 1000.0,
                                );
                                encoded_partial = true;
                            }
                        }
                    }
                }
            }

            if !encoded_partial {
                let encode_started = Instant::now();
                if let Err(err) = encode_bgra(
                    &session.scratch,
                    desc.Width,
                    desc.Height,
                    current,
                    &frame_tx,
                    &mut jpeg_resize_image,
                ) {
                    settings.note(format!("capture backend: DXGI encode failed ({err})"));
                    break;
                }
                settings.set_timings(
                    capture_ms,
                    encode_started.elapsed().as_secs_f32() * 1000.0,
                );
                last_full = Some((desc.Width, desc.Height, target_width));
                frames_since_full = 0;
                last_full_at = Instant::now();
            } else {
                frames_since_full += 1;
            }
            if last_report.elapsed() >= Duration::from_secs(3) {
                let screen = desc.Width as u64 * desc.Height as u64;
                let reason = if !encoded_partial && route_reason == "dirty" {
                    "coverage"
                } else {
                    route_reason
                };
                match dirty.as_ref() {
                    Some(d) => settings.note(format!(
                        "DXGI frame: {} ({reason}), {} raw -> {} crops, {}% area, {} metadata",
                        if encoded_partial { "partial" } else { "full" },
                        d.raw_count,
                        d.rects.len(),
                        if screen > 0 { d.area * 100 / screen } else { 0 },
                        info.TotalMetadataBufferSize
                    )),
                    None => settings.note(format!(
                        "DXGI frame: {} ({reason}), no dirty rectangles, {} metadata",
                        if encoded_partial { "partial" } else { "full" },
                        info.TotalMetadataBufferSize
                    )),
                }
                last_report = Instant::now();
            }
            last = Instant::now();
        }
    }

    /// Runs DXGI while the normal desktop is active and falls back to the GDI
    /// desktop follower for Winlogon/UAC or when the pointer must be embedded.
    fn start_desktop_hybrid(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        frame_tx: SyncSender<crate::protocol::Frame>,
        error: Arc<Mutex<Option<String>>>,
        stop: Arc<AtomicBool>,
        video_tx: VideoTx,
    ) -> Result<JoinHandle<()>, String> {
        let monitor = monitor.clone();
        std::thread::Builder::new()
            .name("rdesk-desktop-capture".to_string())
            .spawn(move || {
                keep_display_awake();
                let mut dxgi: Option<(Arc<AtomicBool>, JoinHandle<()>, Arc<AtomicBool>)> = None;
                let mut gdi: Option<(Arc<AtomicBool>, JoinHandle<()>)> = None;
                let mut mode = "none";
                // After DXGI stops we keep capturing with GDI and retry
                // duplication with a backoff. A transient driver or display
                // power event then recovers instead of freezing the image.
                let mut dxgi_failures = 0u32;
                let mut dxgi_started_at = Instant::now();
                let mut dxgi_retry_at = Instant::now();

                while !stop.load(Ordering::Relaxed) {
                    let desktop = desktop::input_desktop_name();

                    if let Some((_, _, alive)) = &dxgi {
                        if !alive.load(Ordering::Relaxed) {
                            if let Some((dxgi_stop, handle, _)) = dxgi.take() {
                                dxgi_stop.store(true, Ordering::Relaxed);
                                let _ = handle.join();
                            }
                            let ran = dxgi_started_at.elapsed();
                            if desktop != "Default" {
                                // A secure desktop or UAC prompt ended the
                                // duplication on purpose. Reopen it as soon as
                                // the normal desktop returns.
                                dxgi_failures = 0;
                                dxgi_retry_at = Instant::now();
                                settings.note(
                                    "capture backend: DXGI stopped on a desktop switch"
                                        .to_string(),
                                );
                            } else {
                                if ran >= Duration::from_secs(20) {
                                    // It worked for a while, so this is a new
                                    // problem rather than a broken adapter.
                                    dxgi_failures = 0;
                                }
                                dxgi_failures = dxgi_failures.saturating_add(1);
                                let delay = dxgi_retry_delay(dxgi_failures);
                                dxgi_retry_at = Instant::now() + delay;
                                settings.note(format!(
                                    "capture backend: DXGI stopped after {} s; retrying in {} s",
                                    ran.as_secs(),
                                    delay.as_secs()
                                ));
                            }
                            mode = "none";
                        }
                    }

                    let want_dxgi = desktop == "Default"
                        && !settings.draw_cursor()
                        && Instant::now() >= dxgi_retry_at;

                    if want_dxgi && mode != "dxgi" {
                        if let Some((gdi_stop, handle)) = gdi.take() {
                            gdi_stop.store(true, Ordering::Relaxed);
                            let _ = handle.join();
                        }
                        let dxgi_stop = Arc::new(AtomicBool::new(false));
                        match start_dxgi(
                            &monitor,
                            settings.clone(),
                            frame_tx.clone(),
                            error.clone(),
                            dxgi_stop.clone(),
                            video_tx.clone(),
                        ) {
                            Ok((handle, alive)) => {
                                dxgi = Some((dxgi_stop, handle, alive));
                                dxgi_started_at = Instant::now();
                                mode = "dxgi";
                            }
                            Err(err) => {
                                dxgi_failures = dxgi_failures.saturating_add(1);
                                let delay = dxgi_retry_delay(dxgi_failures);
                                dxgi_retry_at = Instant::now() + delay;
                                settings.note(format!(
                                    "capture backend: DXGI failed ({err}); using GDI, retrying in {} s",
                                    delay.as_secs()
                                ));
                                if settings.video() {
                                    send_video_mode(&video_tx, false, "", 0, 0, 0);
                                }
                                mode = "none";
                            }
                        }
                    }

                    let want_gdi = !want_dxgi;
                    if want_gdi && mode != "gdi" {
                        if let Some((dxgi_stop, handle, _)) = dxgi.take() {
                            dxgi_stop.store(true, Ordering::Relaxed);
                            let _ = handle.join();
                        }
                        let gdi_stop = Arc::new(AtomicBool::new(false));
                        match start_desktop_gdi(
                            &monitor,
                            settings.clone(),
                            frame_tx.clone(),
                            error.clone(),
                            gdi_stop.clone(),
                            video_tx.clone(),
                        ) {
                            Ok(handle) => {
                                gdi = Some((gdi_stop, handle));
                                mode = "gdi";
                                settings.note(format!("capture backend: GDI ({desktop})"));
                            }
                            Err(err) => {
                                if let Ok(mut slot) = error.lock() {
                                    *slot = Some(err);
                                }
                                break;
                            }
                        }
                    }

                    std::thread::sleep(Duration::from_millis(200));
                }

                if let Some((dxgi_stop, handle, _)) = dxgi.take() {
                    dxgi_stop.store(true, Ordering::Relaxed);
                    let _ = handle.join();
                }
                if let Some((gdi_stop, handle)) = gdi.take() {
                    gdi_stop.store(true, Ordering::Relaxed);
                    let _ = handle.join();
                }
                allow_display_sleep();
            })
            .map_err(|err| format!("Could not start the desktop capture thread: {err}"))
    }

    /// Delay before the next duplication attempt. The first retry is quick
    /// because the usual cause is a transient display power or mode change.
    fn dxgi_retry_delay(failures: u32) -> Duration {
        match failures {
            0 | 1 => Duration::from_secs(1),
            2 => Duration::from_secs(3),
            3 => Duration::from_secs(10),
            _ => Duration::from_secs(60),
        }
    }

    /// Captures the active input desktop, switching between Default and the
    /// Winlogon/UAC desktops. Runs entirely on its own thread; GDI is used for
    /// every desktop because WGC cannot capture the secure desktop.
    fn start_desktop_gdi(
        monitor: &Monitor,
        settings: Arc<LiveSettings>,
        frame_tx: SyncSender<crate::protocol::Frame>,
        error: Arc<Mutex<Option<String>>>,
        stop: Arc<AtomicBool>,
        video_tx: VideoTx,
    ) -> Result<JoinHandle<()>, String> {
        let configured = monitor.clone();
        std::thread::Builder::new()
            .name("rdesk-desktop-capture".to_string())
            .spawn(move || {
                let mut attached: Option<String> = None;
                let mut desktop_handle: desktop::HDESK = std::ptr::null_mut();
                let mut current_monitor = configured.clone();
                let mut last_probe = Instant::now() - Duration::from_secs(1);
                let mut last_frame = Instant::now() - Duration::from_secs(1);
                let mut geometry_at = Instant::now() - Duration::from_secs(2);
                let mut surface = match GdiSurface::new(
                    current_monitor.width.max(1) as i32,
                    current_monitor.height.max(1) as i32,
                ) {
                    Ok(surface) => surface,
                    Err(err) => {
                        if let Ok(mut slot) = error.lock() {
                            *slot = Some(err);
                        }
                        return;
                    }
                };
                let mut encoder = GdiEncoder::new(video_tx, &settings);

                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }

                    if last_probe.elapsed() >= Duration::from_millis(250) {
                        last_probe = Instant::now();
                        if let Some((name, handle)) = desktop::open_input_desktop() {
                            if attached.as_deref() != Some(name.as_str()) {
                                if desktop::set_thread_desktop(handle) {
                                    desktop::close_desktop(desktop_handle);
                                    desktop_handle = handle;
                                    attached = Some(name.clone());
                                    current_monitor =
                                        select_monitor(configured.index, &configured);
                                    eprintln!("capture desktop: {name}");
                                } else {
                                    desktop::close_desktop(handle);
                                }
                            } else {
                                desktop::close_desktop(handle);
                            }
                        }
                    }

                    let current = settings.get();
                    let interval =
                        Duration::from_millis(1000 / current.fps.max(5) as u64);
                    if last_frame.elapsed() < interval {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    last_frame = Instant::now();

                    // Follow display-mode changes on the current desktop, but
                    // do not enumerate the monitors on every single frame.
                    if geometry_at.elapsed() >= Duration::from_millis(500) {
                        geometry_at = Instant::now();
                        current_monitor = refresh_selected_monitor(&current_monitor);
                    }
                    let frame_monitor = current_monitor.clone();
                    if let Err(err) = surface.ensure_size(
                        frame_monitor.width.max(1) as i32,
                        frame_monitor.height.max(1) as i32,
                    ) {
                        if let Ok(mut slot) = error.lock() {
                            *slot = Some(err);
                        }
                        break;
                    }
                    let capture_started = Instant::now();
                    let shape = match surface.capture(&frame_monitor, settings.draw_cursor()) {
                        Ok(shape) => shape,
                        Err(_) => {
                            // BitBlt can fail transiently while a desktop is
                            // switching; keep the thread alive and retry.
                            std::thread::sleep(Duration::from_millis(200));
                            continue;
                        }
                    };
                    settings.set_cursor_shape(shape);
                    let capture_ms = capture_started.elapsed().as_secs_f32() * 1000.0;
                    let width = surface.width as u32;
                    let height = surface.height as u32;
                    if let Err(err) = encoder.encode(
                        surface.pixels_mut(),
                        width,
                        height,
                        &settings,
                        &frame_tx,
                        capture_ms,
                    ) {
                        if let Ok(mut slot) = error.lock() {
                            *slot = Some(err);
                        }
                        break;
                    }
                }

                desktop::close_desktop(desktop_handle);
            })
            .map_err(|err| format!("Could not start the desktop capture thread: {err}"))
    }

    fn select_monitor(index: usize, fallback: &Monitor) -> Monitor {
        if index == crate::capture::ALL_MONITORS_INDEX {
            return list_monitors()
                .ok()
                .and_then(|monitors| crate::capture::all_monitors_monitor(&monitors))
                .unwrap_or_else(|| fallback.clone());
        }
        list_monitors()
            .ok()
            .and_then(|monitors| {
                monitors
                    .get(index)
                    .cloned()
                    .or_else(|| monitors.first().cloned())
            })
            .unwrap_or_else(|| fallback.clone())
    }

    /// Refresh the configured monitor's geometry after display changes. The
    /// all-displays sentinel is recomputed as the current bounding box.
    fn refresh_selected_monitor(configured: &Monitor) -> Monitor {
        if configured.index == crate::capture::ALL_MONITORS_INDEX {
            return list_monitors()
                .ok()
                .and_then(|monitors| crate::capture::all_monitors_monitor(&monitors))
                .unwrap_or_else(|| configured.clone());
        }
        monitor_by_name(&configured.name).unwrap_or_else(|| configured.clone())
    }

    fn cursor_shapes() -> &'static std::collections::HashMap<isize, &'static str> {
        use std::collections::HashMap;
        use std::sync::OnceLock;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            LoadCursorW, IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_HELP, IDC_IBEAM,
            IDC_NO, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_UPARROW,
            IDC_WAIT,
        };

        static SHAPES: OnceLock<HashMap<isize, &'static str>> = OnceLock::new();
        SHAPES.get_or_init(|| unsafe {
            let mut shapes = HashMap::new();
            for (id, name) in [
                (IDC_ARROW, "default"),
                (IDC_IBEAM, "text"),
                (IDC_HAND, "pointer"),
                (IDC_WAIT, "wait"),
                (IDC_APPSTARTING, "progress"),
                (IDC_CROSS, "crosshair"),
                (IDC_SIZENS, "ns-resize"),
                (IDC_SIZEWE, "ew-resize"),
                (IDC_SIZENWSE, "nwse-resize"),
                (IDC_SIZENESW, "nesw-resize"),
                (IDC_SIZEALL, "move"),
                (IDC_NO, "not-allowed"),
                (IDC_HELP, "help"),
                (IDC_UPARROW, "default"),
            ] {
                let handle = LoadCursorW(std::ptr::null_mut(), id);
                if !handle.is_null() {
                    shapes.insert(handle as isize, name);
                }
            }
            shapes
        })
    }

    /// Reusable GDI capture surface. Creating a compatible DC and DIB section
    /// for every frame was a large part of the capture time.
    struct GdiSurface {
        memory: windows_sys::Win32::Graphics::Gdi::HDC,
        bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
        previous: windows_sys::Win32::Graphics::Gdi::HGDIOBJ,
        bits: *mut std::ffi::c_void,
        width: i32,
        height: i32,
        /// Last all-displays geometry painted over the black gap background.
        last_all_monitor: Option<Monitor>,
    }

    // The surface is created and used only by one capture thread.
    unsafe impl Send for GdiSurface {}

    impl GdiSurface {
        fn new(width: i32, height: i32) -> Result<Self, String> {
            use std::mem::{size_of, zeroed};
            use windows_sys::Win32::Graphics::Gdi::{
                CreateCompatibleDC, CreateDIBSection, DeleteDC, GetDC, ReleaseDC, SelectObject,
                BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
            };

            unsafe {
                let screen = GetDC(std::ptr::null_mut());
                if screen.is_null() {
                    return Err("Could not get the screen device context".to_string());
                }
                let memory = CreateCompatibleDC(screen);
                if memory.is_null() {
                    ReleaseDC(std::ptr::null_mut(), screen);
                    return Err("Could not create a capture device context".to_string());
                }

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

                let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
                let bitmap = CreateDIBSection(
                    screen,
                    &info,
                    DIB_RGB_COLORS,
                    &mut bits,
                    std::ptr::null_mut(),
                    0,
                );
                if bitmap.is_null() || bits.is_null() {
                    DeleteDC(memory);
                    ReleaseDC(std::ptr::null_mut(), screen);
                    return Err("Could not allocate the capture bitmap".to_string());
                }

                let previous = SelectObject(memory, bitmap);
                ReleaseDC(std::ptr::null_mut(), screen);
                Ok(Self {
                    memory,
                    bitmap,
                    previous,
                    bits,
                    width,
                    height,
                    last_all_monitor: None,
                })
            }
        }

        fn ensure_size(&mut self, width: i32, height: i32) -> Result<(), String> {
            if self.width == width && self.height == height {
                return Ok(());
            }
            *self = Self::new(width, height)?;
            Ok(())
        }

        fn capture(
            &mut self,
            monitor: &Monitor,
            draw_cursor: bool,
        ) -> Result<&'static str, String> {
            use std::mem::{size_of, zeroed};
            use windows_sys::Win32::Graphics::Gdi::{
                BitBlt, GetDC, PatBlt, ReleaseDC, BLACKNESS, CAPTUREBLT, SRCCOPY,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                DrawIconEx, GetCursorInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL,
            };

            let width = self.width;
            let height = self.height;
            unsafe {
                let screen = GetDC(std::ptr::null_mut());
                if screen.is_null() {
                    return Err("Could not get the screen device context".to_string());
                }
                if monitor.index == crate::capture::ALL_MONITORS_INDEX
                    && self.last_all_monitor.as_ref() != Some(monitor)
                {
                    // Gaps between non-aligned monitors are part of the
                    // bounding box; make them deterministically black only
                    // when the composite geometry changes, not every frame.
                    let _ = PatBlt(self.memory, 0, 0, width, height, BLACKNESS);
                    self.last_all_monitor = Some(monitor.clone());
                }
                let copied = BitBlt(
                    self.memory,
                    0,
                    0,
                    width,
                    height,
                    screen,
                    monitor.x,
                    monitor.y,
                    SRCCOPY | CAPTUREBLT,
                );

                let mut cursor: CURSORINFO = zeroed();
                cursor.cbSize = size_of::<CURSORINFO>() as u32;
                let got_cursor = GetCursorInfo(&mut cursor);
                let visible = got_cursor != 0
                    && cursor.flags & CURSOR_SHOWING != 0
                    && !cursor.hCursor.is_null();
                let shape = if visible {
                    cursor_shapes()
                        .get(&(cursor.hCursor as isize))
                        .copied()
                        .unwrap_or("default")
                } else {
                    "none"
                };

                if copied != 0 && draw_cursor && visible {
                    let cursor_x = cursor.ptScreenPos.x - monitor.x;
                    let cursor_y = cursor.ptScreenPos.y - monitor.y;
                    if cursor_x >= 0 && cursor_y >= 0 && cursor_x < width && cursor_y < height {
                        DrawIconEx(
                            self.memory,
                            cursor_x,
                            cursor_y,
                            cursor.hCursor,
                            0,
                            0,
                            0,
                            std::ptr::null_mut(),
                            DI_NORMAL,
                        );
                    }
                }
                ReleaseDC(std::ptr::null_mut(), screen);
                if copied == 0 {
                    return Err(
                        "BitBlt failed; the desktop may be locked or unavailable".to_string()
                    );
                }
                Ok(shape)
            }
        }

        fn pixels(&self) -> &[u8] {
            unsafe {
                std::slice::from_raw_parts(
                    self.bits as *const u8,
                    self.width as usize * self.height as usize * 4,
                )
            }
        }

        fn pixels_mut(&mut self) -> &mut [u8] {
            unsafe {
                std::slice::from_raw_parts_mut(
                    self.bits as *mut u8,
                    self.width as usize * self.height as usize * 4,
                )
            }
        }
    }

    impl Drop for GdiSurface {
        fn drop(&mut self) {
            use windows_sys::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
            unsafe {
                SelectObject(self.memory, self.previous);
                DeleteObject(self.bitmap);
                DeleteDC(self.memory);
            }
        }
    }

    /// Current pointer shape for the viewer's local cursor.
    fn current_cursor_shape() -> &'static str {
        use std::mem::{size_of, zeroed};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetCursorInfo, CURSORINFO, CURSOR_SHOWING,
        };

        unsafe {
            let mut cursor: CURSORINFO = zeroed();
            cursor.cbSize = size_of::<CURSORINFO>() as u32;
            if GetCursorInfo(&mut cursor) == 0
                || cursor.flags & CURSOR_SHOWING == 0
                || cursor.hCursor.is_null()
            {
                return "none";
            }
            cursor_shapes()
                .get(&(cursor.hCursor as isize))
                .copied()
                .unwrap_or("default")
        }
    }

    /// One-shot capture used for the preflight check.
    fn capture_gdi_frame(
        monitor: &Monitor,
        draw_cursor: bool,
    ) -> Result<(Vec<u8>, &'static str), String> {
        let mut surface =
            GdiSurface::new(monitor.width.max(1) as i32, monitor.height.max(1) as i32)?;
        let shape = surface.capture(monitor, draw_cursor)?;
        Ok((surface.pixels().to_vec(), shape))
    }

    #[cfg(test)]
    mod gdi_tests {
        use super::*;

        #[test]
        #[ignore = "requires an interactive Windows desktop"]
        fn gdi_fallback_captures_a_frame() {
            let monitors = crate::capture::list_monitors().expect("monitors");
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(
                    monitors[0].x + 400,
                    monitors[0].y + 400,
                );
            }
            std::thread::sleep(Duration::from_millis(80));
            let live = Arc::new(LiveSettings::new(CaptureSettings::clamped(15, 72, 1600)));
            let (tx, rx) = sync_channel(1);
            let error = Arc::new(Mutex::new(None));
            let stop = Arc::new(AtomicBool::new(false));
            let handle = start_gdi(
                &monitors[0],
                live,
                tx,
                error.clone(),
                stop.clone(),
                None,
            )
            .expect("gdi start");
            let frame = rx.recv_timeout(Duration::from_secs(5)).expect("a frame");
            assert!(frame.width > 0 && frame.height > 0);
            assert!(frame.jpeg.len() > 1000);
            assert!(error.lock().expect("error lock").is_none());
            let out = std::env::temp_dir().join("rdesk-gdi-test.jpg");
            std::fs::write(&out, &frame.jpeg).expect("write frame");
            eprintln!("gdi frame at {}", out.display());
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
pub use stream_impl::CaptureSession;

#[cfg(target_os = "linux")]
pub use crate::capture_linux::CaptureSession;

#[cfg(not(any(windows, target_os = "linux")))]
pub struct CaptureSession;

#[cfg(not(any(windows, target_os = "linux")))]
impl CaptureSession {
    pub fn start(_monitor: &Monitor, _settings: Arc<LiveSettings>) -> Result<Self, String> {
        Err("Screen capture is not available on this platform".to_string())
    }

    pub fn start_with_video(
        _monitor: &Monitor,
        _settings: Arc<LiveSettings>,
        _video_tx: Option<tokio::sync::mpsc::UnboundedSender<crate::protocol::ServerMsg>>,
    ) -> Result<Self, String> {
        Err("Screen capture is not available on this platform".to_string())
    }

    pub fn start_desktop(
        _monitor: &Monitor,
        _settings: Arc<LiveSettings>,
        _video_tx: Option<tokio::sync::mpsc::UnboundedSender<crate::protocol::ServerMsg>>,
    ) -> Result<Self, String> {
        Err("Screen capture is not available on this platform".to_string())
    }

    pub fn take_frames(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<crate::protocol::Frame>> {
        None
    }

    pub fn error_handle(&self) -> Arc<std::sync::Mutex<Option<String>>> {
        Arc::new(std::sync::Mutex::new(None))
    }

    pub fn backend_name(&self) -> &'static str {
        "unsupported"
    }

    pub fn startup_note(&self) -> Option<&str> {
        None
    }

    pub fn stop(&mut self) {}
}

#[cfg(not(any(windows, target_os = "linux")))]
mod other {
    use super::*;

    pub fn enable_dpi_awareness() {}

    /// No capture backend, so there is nothing to enumerate. This is not an
    /// error: the viewer app starts on these platforms and simply has no host.
    pub fn list_monitors() -> Result<Vec<Monitor>, String> {
        Ok(Vec::new())
    }

    pub fn list_monitors_fresh() -> Result<Vec<Monitor>, String> {
        list_monitors()
    }

    pub fn monitor_by_name(_name: &str) -> Option<Monitor> {
        None
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub use other::{
    enable_dpi_awareness, list_monitors, list_monitors_fresh, monitor_by_name,
};

#[cfg(target_os = "linux")]
pub use crate::capture_linux::{
    enable_dpi_awareness, list_monitors, list_monitors_fresh, monitor_by_name,
};

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::protocol::CaptureSettings;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn desktop_capture_smoke_frame() {
        let monitors = list_monitors().expect("monitors");
        let live = Arc::new(LiveSettings::new(CaptureSettings::clamped(5, 72, 1600)));
        let mut session =
            CaptureSession::start_desktop(&monitors[0], live, None).expect("desktop capture session");
        let frames = session.take_frames().expect("frame receiver");
        let frame = frames
            .recv_timeout(Duration::from_secs(10))
            .expect("a captured desktop frame");
        assert!(frame.width > 0 && frame.height > 0);
        assert!(frame.jpeg.len() > 1000);
        session.stop();
    }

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
        let out = std::path::Path::new("D:\\rdesk-reference\\capture-smoke.jpg");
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
