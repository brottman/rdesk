//! Hardware H.264 encoding through Media Foundation.
//!
//! Hardware encoders are asynchronous MFTs. The encoder pumps
//! `INFTransform` events through an `IMFAsyncCallback`, collects Annex B
//! access units on the Media Foundation callback thread, and hands them to the
//! capture loop. The layer is deliberately independent of the session engine so
//! it can be probed with a synthetic pattern before it is wired into capture.

use std::mem::ManuallyDrop;
use std::ptr;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::{Interface, Ref};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;

/// Encoder tuning. Dimensions must be even.
#[derive(Debug, Clone, Copy)]
pub struct H264Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Target bitrate in bits per second.
    pub bitrate: u32,
}

impl H264Config {
    pub fn for_preset(width: u32, height: u32, fps: u32, quality: u8) -> Self {
        // Keep the H.264 tiers distinct even though the JPEG Speed preset now
        // shares Balanced's 1600 px width. Desktop text benefits more from a
        // higher bitrate than from a larger frame.
        let bitrate = match quality {
            0..=55 => 8_000_000,
            56..=72 => 12_000_000,
            _ => 18_000_000,
        };
        Self {
            width: width.max(2) & !1,
            height: height.max(2) & !1,
            fps: fps.clamp(5, 60),
            bitrate,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EncodedFrame {
    /// Annex B H.264 access unit.
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// The encoder marked the sample as a clean point.
    pub clean: bool,
    /// The access unit actually contains an IDR slice.
    pub idr: bool,
    /// NAL units and coded slices in the access unit, for diagnostics.
    pub nals: u16,
    pub slices: u16,
    /// Presentation timestamp in milliseconds, monotonically increasing.
    pub pts_ms: u64,
}

struct EncoderInner {
    transform: Option<IMFTransform>,
    events: Option<IMFMediaEventGenerator>,
    output_buffer_size: u32,
    /// Whether the encoder emits Annex B natively. `None` until the first
    /// sample shows which framing it uses; AVCC samples need converting on
    /// every frame, not just the first.
    annex_b: Option<bool>,
    /// Last presentation timestamp and how often the encoder emitted samples
    /// out of presentation order (a sign that it is using B-frames).
    last_pts: i64,
    pts_regressions: u64,
    frames: Vec<EncodedFrame>,
    closed: bool,
}

impl EncoderInner {
    fn collect_output(&mut self) -> Result<(), String> {
        if self.closed {
            return Ok(());
        }
        let Some(transform) = self.transform.clone() else {
            return Ok(());
        };
        loop {
            let mut output = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(None),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            // Some encoders advertise PROVIDES_SAMPLES but still accept a
            // caller-owned buffer. Supplying one is harmless and avoids a
            // driver-specific E_UNEXPECTED on the first output.
            let sample = unsafe { MFCreateSample() }
                .map_err(|err| format!("Could not create an output sample: {err}"))?;
            let buffer = unsafe { MFCreateMemoryBuffer(self.output_buffer_size.max(4_000_000)) }
                .map_err(|err| format!("Could not allocate an output buffer: {err}"))?;
            unsafe { sample.AddBuffer(&buffer) }
                .map_err(|err| format!("Could not attach the output buffer: {err}"))?;
            output[0].pSample = ManuallyDrop::new(Some(sample));

            let mut status = 0u32;
            let result = unsafe { transform.ProcessOutput(0, &mut output, &mut status) };
            let events = unsafe { ManuallyDrop::take(&mut output[0].pEvents) };
            drop(events);
            let sample = unsafe { ManuallyDrop::take(&mut output[0].pSample) };

            match result {
                Ok(()) => {
                    if let Some(sample) = sample {
                        if let Some(frame) = self.read_sample(&sample)? {
                            self.frames.push(frame);
                        }
                    }
                }
                Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                // Some hardware MFTs report E_UNEXPECTED instead of
                // NEED_MORE_INPUT when the output queue is not ready yet.
                Err(err) if err.code().0 as u32 == 0x8000_FFFF => break,
                Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    if let Ok(new_type) = unsafe { transform.GetOutputAvailableType(0, 0) } {
                        unsafe { transform.SetOutputType(0, &new_type, 0) }
                            .map_err(|e| format!("Encoder output type change failed: {e}"))?;
                        if let Ok(info) = unsafe { transform.GetOutputStreamInfo(0) } {
                            self.output_buffer_size = info
                                .cbSize
                                .max(self.output_buffer_size)
                                .max(1_000_000);
                        }
                        continue;
                    }
                    return Err(
                        "The encoder requested a stream change with no output type".to_string(),
                    );
                }
                Err(err) => return Err(format!("Encoder output failed: {err}")),
            }
        }
        Ok(())
    }

    fn read_sample(&mut self, sample: &IMFSample) -> Result<Option<EncodedFrame>, String> {
        let contiguous = unsafe { sample.ConvertToContiguousBuffer() }
            .map_err(|err| format!("Could not flatten the encoder output: {err}"))?;
        let mut source: *mut u8 = ptr::null_mut();
        let mut length = 0u32;
        unsafe { contiguous.Lock(&mut source, None, Some(&mut length)) }
            .map_err(|err| format!("Could not lock the encoded buffer: {err}"))?;
        let mut data = Vec::new();
        if !source.is_null() && length > 0 {
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(source, length as usize) });
        }
        let _ = unsafe { contiguous.Unlock() };
        if data.is_empty() {
            return Ok(None);
        }

        let data = match self.annex_b {
            // The encoder already emits Annex B start codes.
            Some(true) => data,
            // AVCC length prefixes must be rewritten on every sample.
            Some(false) => avcc_to_annexb(&data),
            None => {
                if starts_annex_b(&data) {
                    self.annex_b = Some(true);
                    data
                } else {
                    let converted = avcc_to_annexb(&data);
                    if starts_annex_b(&converted) {
                        self.annex_b = Some(false);
                        converted
                    } else {
                        // Unknown framing: pass it through and let the viewer
                        // decide rather than corrupting a valid stream.
                        self.annex_b = Some(true);
                        data
                    }
                }
            }
        };

        let clean = unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }
            .map(|value| value != 0)
            .unwrap_or(false);
        let (nals, idr, slices) = nal_summary(&data);
        let keyframe = clean || idr;
        let time = unsafe { sample.GetSampleTime() }.unwrap_or(0);
        if time < self.last_pts {
            self.pts_regressions = self.pts_regressions.saturating_add(1);
        }
        self.last_pts = time;
        Ok(Some(EncodedFrame {
            data,
            keyframe,
            clean,
            idr,
            nals,
            slices,
            pts_ms: (time.max(0) as u64) * 1000 / 10_000_000,
        }))
    }
}

struct CallbackState {
    inner: Arc<Mutex<EncoderInner>>,
    signal: SyncSender<()>,
    self_ref: Arc<Mutex<Option<IMFAsyncCallback>>>,
}

#[windows::core::implement(IMFAsyncCallback)]
struct EventCallback {
    state: Arc<CallbackState>,
}

impl IMFAsyncCallback_Impl for EventCallback_Impl {
    fn GetParameters(
        &self,
        pdwflags: *mut u32,
        pdwqueue: *mut u32,
    ) -> windows::core::Result<()> {
        unsafe {
            *pdwflags = 0;
            *pdwqueue = MFASYNC_CALLBACK_QUEUE_STANDARD;
        }
        Ok(())
    }

    fn Invoke(&self, result: Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        let state = &self.state;
        if let Ok(inner) = state.inner.lock() {
            if inner.closed {
                return Ok(());
            }
            if let Some(events) = inner.events.clone() {
                if let Ok(result_ref) = result.ok() {
                    let _ = unsafe { events.EndGetEvent(result_ref) };
                }
                // Re-arm before releasing the encoder lock so no event is lost.
                if let Ok(self_ref) = state.self_ref.lock() {
                    if let Some(callback) = self_ref.as_ref() {
                        let _ = unsafe { events.BeginGetEvent(callback, None) };
                    }
                }
            }
        }
        let _ = state.signal.try_send(());
        Ok(())
    }
}

pub struct H264Encoder {
    inner: Arc<Mutex<EncoderInner>>,
    callback: Option<IMFAsyncCallback>,
    signal_rx: Option<Receiver<()>>,
    width: u32,
    height: u32,
    fps: u32,
    frame_index: u64,
    /// Wall-clock start so sample timestamps follow the real capture cadence.
    started: std::time::Instant,
    last_sample_time: i64,
    inputs: u64,
    not_accepting: u64,
    nv12: Vec<u8>,
    backend: String,
    hardware: bool,
}

impl H264Encoder {
    /// Finds the first usable hardware H.264 encoder MFT and configures it.
    pub fn new(config: H264Config) -> Result<Self, String> {
        if config.width < 2 || config.height < 2 {
            return Err("H.264 dimensions are too small".to_string());
        }
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)
                .map_err(|err| format!("Media Foundation startup failed: {err}"))?;
        }

        let activates = match enumerate_hardware_encoders() {
            Ok(list) => list,
            Err(err) => {
                unsafe {
                    let _ = MFShutdown();
                }
                return Err(err);
            }
        };
        if activates.is_empty() {
            unsafe {
                let _ = MFShutdown();
            }
            return Err("No hardware H.264 encoder is available".to_string());
        }

        let mut last_error = String::new();
        for activate in activates {
            let name = activate_name(&activate);
            match Self::from_activate(&activate, &config, name.clone()) {
                Ok(encoder) => return Ok(encoder),
                Err(err) => last_error = format!("{name}: {err}"),
            }
        }

        unsafe {
            let _ = MFShutdown();
        }
        Err(if last_error.is_empty() {
            "No hardware H.264 encoder could be configured".to_string()
        } else {
            format!("No hardware H.264 encoder could be configured ({last_error})")
        })
    }

    fn from_activate(
        activate: &IMFActivate,
        config: &H264Config,
        backend: String,
    ) -> Result<Self, String> {
        let transform: IMFTransform = unsafe { activate.ActivateObject() }
            .map_err(|err| format!("Could not activate the encoder: {err}"))?;

        let is_async = unsafe { transform.GetAttributes() }
            .ok()
            .and_then(|attributes| unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) }.ok())
            .unwrap_or(0)
            != 0;
        if is_async {
            if let Ok(attributes) = unsafe { transform.GetAttributes() } {
                unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }
                    .map_err(|err| format!("Could not unlock the async encoder: {err}"))?;
                let _ = unsafe { attributes.SetUINT32(&MF_LOW_LATENCY, 1) };
            }
        }

        let (profile, level) = configure_types(&transform, config)?;
        let rate_control = configure_rate_control(&transform, config);
        let backend = format!("{backend} (profile {profile}, level {level}, {rate_control})");
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|err| format!("Could not begin encoder streaming: {err}"))?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|err| format!("Could not start encoder streaming: {err}"))?;
        }
        let info = unsafe { transform.GetOutputStreamInfo(0) }
            .map_err(|err| format!("Could not read the encoder output info: {err}"))?;
        let output_buffer_size = info.cbSize.max(config.width * config.height).max(1_000_000);

        let inner = Arc::new(Mutex::new(EncoderInner {
            transform: Some(transform.clone()),
            events: None,
            output_buffer_size,
            annex_b: None,
            last_pts: 0,
            pts_regressions: 0,
            frames: Vec::new(),
            closed: false,
        }));

        let (callback, signal_rx) = if is_async {
            let events: IMFMediaEventGenerator = transform
                .cast()
                .map_err(|err| format!("The encoder has no event generator: {err}"))?;
            let (signal_tx, signal_rx) = sync_channel(16);
            let self_ref: Arc<Mutex<Option<IMFAsyncCallback>>> = Arc::new(Mutex::new(None));
            let state = Arc::new(CallbackState {
                inner: inner.clone(),
                signal: signal_tx,
                self_ref: self_ref.clone(),
            });
            let callback: IMFAsyncCallback = EventCallback { state }.into();
            if let Ok(mut slot) = self_ref.lock() {
                *slot = Some(callback.clone());
            }
            {
                let mut guard = inner
                    .lock()
                    .map_err(|_| "The encoder state is poisoned".to_string())?;
                guard.events = Some(events.clone());
            }
            unsafe { events.BeginGetEvent(&callback, None) }
                .map_err(|err| format!("Could not start encoder events: {err}"))?;
            (Some(callback), Some(signal_rx))
        } else {
            (None, None)
        };

        Ok(Self {
            inner,
            callback,
            signal_rx,
            width: config.width,
            height: config.height,
            fps: config.fps,
            frame_index: 0,
            started: std::time::Instant::now(),
            last_sample_time: 0,
            inputs: 0,
            not_accepting: 0,
            nv12: vec![0u8; (config.width * config.height * 3 / 2) as usize],
            backend,
            hardware: true,
        })
    }

    pub fn backend_name(&self) -> &str {
        &self.backend
    }

    /// How often the encoder returned samples in non-presentation order.
    pub fn pts_regressions(&self) -> u64 {
        self.inner
            .lock()
            .map(|inner| inner.pts_regressions)
            .unwrap_or(0)
    }

    /// Frames accepted by the encoder and frames refused because its input
    /// queue was full even after draining.
    pub fn input_stats(&self) -> (u64, u64) {
        (self.inputs, self.not_accepting)
    }

    pub fn is_hardware(&self) -> bool {
        self.hardware
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Collects encoder output without submitting a new frame. Used when the
    /// desktop is idle so a delayed access unit is not stranded.
    pub fn poll(&mut self) -> Result<Vec<EncodedFrame>, String> {
        let mut frames = self.take_frames();
        if let Ok(mut inner) = self.inner.lock() {
            inner.collect_output()?;
        }
        frames.extend(self.take_frames());
        Ok(frames)
    }

    /// Encodes one tightly packed BGRA frame.
    pub fn encode(
        &mut self,
        bgra: &[u8],
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>, String> {
        let expected = (self.width * self.height * 4) as usize;
        if bgra.len() < expected {
            return Err(format!(
                "BGRA frame is {} bytes, expected at least {expected}",
                bgra.len()
            ));
        }

        if let Ok(mut inner) = self.inner.lock() {
            // Drain any output left from the previous frame before feeding
            // more input. Some encoders stop emitting NeedInput until their
            // output queue is emptied.
            inner.collect_output()?;
        }
        let mut frames = self.take_frames();
        bgra_to_nv12(bgra, self.width as usize, self.height as usize, &mut self.nv12);

        let buffer = unsafe { MFCreateMemoryBuffer(self.nv12.len() as u32) }
            .map_err(|err| format!("Could not allocate an encoder buffer: {err}"))?;
        {
            let mut target: *mut u8 = ptr::null_mut();
            unsafe { buffer.Lock(&mut target, None, None) }
                .map_err(|err| format!("Could not lock the encoder buffer: {err}"))?;
            if target.is_null() {
                return Err("The encoder buffer returned a null pointer".to_string());
            }
            unsafe {
                ptr::copy_nonoverlapping(self.nv12.as_ptr(), target, self.nv12.len());
                buffer
                    .Unlock()
                    .map_err(|err| format!("Could not unlock the encoder buffer: {err}"))?;
            }
        }
        unsafe { buffer.SetCurrentLength(self.nv12.len() as u32) }
            .map_err(|err| format!("Could not size the encoder buffer: {err}"))?;

        let sample = unsafe { MFCreateSample() }
            .map_err(|err| format!("Could not create an encoder sample: {err}"))?;
        unsafe { sample.AddBuffer(&buffer) }
            .map_err(|err| format!("Could not attach the encoder buffer: {err}"))?;

        // Use the real capture cadence rather than a fixed 30 fps grid. A
        // desktop that only changes a few times per second otherwise starves
        // the rate controller: it budgets one 30 fps frame's worth of bits for
        // a picture that is hundreds of milliseconds old, which smears text.
        let unit = 10_000_000i64 / self.fps.max(1) as i64;
        let elapsed = self.started.elapsed().as_nanos().min(i64::MAX as u128) as i64 / 100;
        let sample_time = elapsed.max(self.last_sample_time + 1);
        let duration = if self.last_sample_time == 0 {
            unit
        } else {
            (sample_time - self.last_sample_time).max(1)
        };
        self.last_sample_time = sample_time;
        unsafe {
            sample
                .SetSampleTime(sample_time)
                .map_err(|err| format!("Could not set the encoder timestamp: {err}"))?;
            sample
                .SetSampleDuration(duration)
                .map_err(|err| format!("Could not set the encoder duration: {err}"))?;
        }
        if force_keyframe || self.frame_index == 0 {
            let _ = unsafe { sample.SetUINT32(&MFSampleExtension_CleanPoint, 1) };
        }

        let transform = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "The encoder state is poisoned".to_string())?;
            inner
                .transform
                .clone()
                .ok_or_else(|| "The encoder is closed".to_string())?
        };
        let mut accepted = false;
        for attempt in 0..3 {
            match unsafe { transform.ProcessInput(0, &sample, 0) } {
                Ok(()) => {
                    accepted = true;
                    break;
                }
                Err(err) if err.code() == MF_E_NOTACCEPTING => {
                    // The input queue is full. Drain the pending output and
                    // give the encoder a moment instead of silently dropping
                    // this frame, which otherwise cuts the stream to a few fps.
                    if let Ok(mut inner) = self.inner.lock() {
                        let _ = inner.collect_output();
                    }
                    frames.extend(self.take_frames());
                    if attempt < 2 {
                        if let Some(rx) = self.signal_rx.as_ref() {
                            let _ = rx.recv_timeout(Duration::from_millis(5));
                        }
                    }
                }
                Err(err) => return Err(format!("Encoder input failed: {err}")),
            }
        }
        if !accepted {
            self.not_accepting = self.not_accepting.saturating_add(1);
            return Ok(frames);
        }
        self.inputs = self.inputs.saturating_add(1);
        self.frame_index += 1;

        if let Some(rx) = self.signal_rx.as_ref() {
            let _ = rx.recv_timeout(Duration::from_millis(10));
        }
        if let Ok(mut inner) = self.inner.lock() {
            inner.collect_output()?;
        }

        frames.extend(self.take_frames());
        Ok(frames)
    }

    fn take_frames(&self) -> Vec<EncodedFrame> {
        self.inner
            .lock()
            .map(|mut inner| std::mem::take(&mut inner.frames))
            .unwrap_or_default()
    }
}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.closed = true;
            inner.events = None;
            inner.transform = None;
        }
        self.callback = None;
        self.signal_rx = None;
        unsafe {
            let _ = MFShutdown();
        }
    }
}

fn enumerate_hardware_encoders() -> Result<Vec<IMFActivate>, String> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut activates: *mut Option<IMFActivate> = ptr::null_mut();
    let mut count = 0u32;
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut activates,
            &mut count,
        )
        .map_err(|err| format!("Could not enumerate H.264 encoders: {err}"))?;
    }
    if activates.is_null() || count == 0 {
        if !activates.is_null() {
            unsafe { CoTaskMemFree(Some(activates as *const _)) };
        }
        return Ok(Vec::new());
    }
    let list = unsafe { std::slice::from_raw_parts(activates, count as usize) }
        .iter()
        .flatten()
        .cloned()
        .collect();
    unsafe { CoTaskMemFree(Some(activates as *const _)) };
    Ok(list)
}

fn activate_name(activate: &IMFActivate) -> String {
    let mut buffer = vec![0u16; 256];
    let mut length = 0u32;
    if unsafe {
        activate.GetString(
            &MFT_FRIENDLY_NAME_Attribute,
            &mut buffer,
            Some(&mut length),
        )
    }
    .is_ok()
    {
        let text: String = buffer
            .into_iter()
            .take_while(|ch| *ch != 0)
            .map(|ch| char::from_u32(ch as u32).unwrap_or('?'))
            .collect();
        if !text.is_empty() {
            return text;
        }
    }
    "Hardware H.264 encoder".to_string()
}

fn set_codec_uint(transform: &IMFTransform, api: &windows::core::GUID, value: u32) -> bool {
    use windows::Win32::System::Variant::{VARIANT, VT_UI4};

    let Ok(codec) = transform.cast::<ICodecAPI>() else {
        return false;
    };
    let mut variant = VARIANT::default();
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_UI4;
        inner.Anonymous.ulVal = value;
    }
    unsafe { codec.SetValue(api, &variant) }.is_ok()
}

/// Configures the encoder through `ICodecAPI`. The MFT's default quality mode
/// can ignore `MF_MT_AVG_BITRATE`, which starves periodic IDRs and smears text
/// for the first frames after every keyframe.
fn configure_rate_control(transform: &IMFTransform, config: &H264Config) -> String {
    let mut missing: Vec<&str> = Vec::new();
    let mut apply = |name: &'static str, api: &windows::core::GUID, value: u32| {
        if !set_codec_uint(transform, api, value) {
            missing.push(name);
        }
    };
    apply(
        "mode",
        &CODECAPI_AVEncCommonRateControlMode,
        eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
    );
    apply("mean", &CODECAPI_AVEncCommonMeanBitRate, config.bitrate);
    apply(
        "max",
        &CODECAPI_AVEncCommonMaxBitRate,
        config.bitrate.saturating_mul(2),
    );
    apply("buffer", &CODECAPI_AVEncCommonBufferSize, config.bitrate / 2);
    // Keep periodic keyframes rare; scene changes and viewer requests still
    // force an IDR through the input sample's clean-point flag.
    apply("gop", &CODECAPI_AVEncMPVGOPSize, 300);
    apply("b-frames", &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
    if missing.is_empty() {
        "all codec settings".to_string()
    } else {
        format!("codec settings missing: {}", missing.join(", "))
    }
}

fn configure_types(transform: &IMFTransform, config: &H264Config) -> Result<(u32, u32), String> {
    let width = config.width;
    let height = config.height;
    let fps = config.fps.max(1);
    let frame_size = ((width as u64) << 32) | height as u64;
    let frame_rate = ((fps as u64) << 32) | 1;
    let aspect = (1u64 << 32) | 1;
    let level = if height > 720 {
        eAVEncH264VLevel4
    } else {
        eAVEncH264VLevel3_1
    };

    let output = unsafe { MFCreateMediaType() }
        .map_err(|err| format!("Could not create the encoder output type: {err}"))?;
    unsafe {
        output
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|err| format!("Output major type failed: {err}"))?;
        output
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
            .map_err(|err| format!("Output subtype failed: {err}"))?;
        output
            .SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate)
            .map_err(|err| format!("Output bitrate failed: {err}"))?;
        let _ = output.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, 300);
        output
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|err| format!("Output interlace mode failed: {err}"))?;
        output
            .SetUINT64(&MF_MT_FRAME_SIZE, frame_size)
            .map_err(|err| format!("Output frame size failed: {err}"))?;
        output
            .SetUINT64(&MF_MT_FRAME_RATE, frame_rate)
            .map_err(|err| format!("Output frame rate failed: {err}"))?;
        output
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, aspect)
            .map_err(|err| format!("Output aspect ratio failed: {err}"))?;
        output
            .SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)
            .map_err(|err| format!("Output profile failed: {err}"))?;
        output
            .SetUINT32(&MF_MT_MPEG2_LEVEL, level.0 as u32)
            .map_err(|err| format!("Output level failed: {err}"))?;
    }

    let input = unsafe { MFCreateMediaType() }
        .map_err(|err| format!("Could not create the encoder input type: {err}"))?;
    unsafe {
        input
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|err| format!("Input major type failed: {err}"))?;
        input
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
            .map_err(|err| format!("Input subtype failed: {err}"))?;
        input
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|err| format!("Input interlace mode failed: {err}"))?;
        input
            .SetUINT64(&MF_MT_FRAME_SIZE, frame_size)
            .map_err(|err| format!("Input frame size failed: {err}"))?;
        input
            .SetUINT64(&MF_MT_FRAME_RATE, frame_rate)
            .map_err(|err| format!("Input frame rate failed: {err}"))?;
        input
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, aspect)
            .map_err(|err| format!("Input aspect ratio failed: {err}"))?;
        let _ = input.SetUINT32(&MF_MT_DEFAULT_STRIDE, width);
    }

    // Hardware encoders usually want the output type first. If the profile or
    // level is rejected, retry with the same type minus those optional hints.
    let mut output_result = unsafe { transform.SetOutputType(0, &output, 0) };
    if output_result.is_err() {
        let relaxed = unsafe { MFCreateMediaType() }
            .map_err(|err| format!("Could not create the relaxed output type: {err}"))?;
        unsafe {
            relaxed
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|err| format!("Relaxed major type failed: {err}"))?;
            relaxed
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|err| format!("Relaxed subtype failed: {err}"))?;
            relaxed
                .SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate)
                .map_err(|err| format!("Relaxed bitrate failed: {err}"))?;
            let _ = relaxed.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, 300);
            relaxed
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|err| format!("Relaxed interlace mode failed: {err}"))?;
            relaxed
                .SetUINT64(&MF_MT_FRAME_SIZE, frame_size)
                .map_err(|err| format!("Relaxed frame size failed: {err}"))?;
            relaxed
                .SetUINT64(&MF_MT_FRAME_RATE, frame_rate)
                .map_err(|err| format!("Relaxed frame rate failed: {err}"))?;
            relaxed
                .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, aspect)
                .map_err(|err| format!("Relaxed aspect ratio failed: {err}"))?;
        }
        output_result = unsafe { transform.SetOutputType(0, &relaxed, 0) };
    }
    output_result.map_err(|err| format!("Could not set the encoder output type: {err}"))?;

    unsafe { transform.SetInputType(0, &input, 0) }
        .map_err(|err| format!("Could not set the encoder input type: {err}"))?;
    let current = unsafe { transform.GetOutputCurrentType(0) }.ok();
    let profile = current
        .as_ref()
        .and_then(|kind| unsafe { kind.GetUINT32(&MF_MT_MPEG2_PROFILE) }.ok())
        .unwrap_or(0);
    let level = current
        .as_ref()
        .and_then(|kind| unsafe { kind.GetUINT32(&MF_MT_MPEG2_LEVEL) }.ok())
        .unwrap_or(0);
    Ok((profile, level))
}

fn bgra_to_nv12(bgra: &[u8], width: usize, height: usize, output: &mut [u8]) {
    let y_len = width * height;
    let (luma, chroma) = output.split_at_mut(y_len);
    for row in 0..height {
        for col in 0..width {
            let index = (row * width + col) * 4;
            let b = bgra[index] as i32;
            let g = bgra[index + 1] as i32;
            let r = bgra[index + 2] as i32;
            let y = 16 + ((47 * r + 157 * g + 16 * b + 128) >> 8);
            luma[row * width + col] = y.clamp(0, 255) as u8;
        }
    }

    for row in (0..height).step_by(2) {
        for col in (0..width).step_by(2) {
            let mut r = 0i32;
            let mut g = 0i32;
            let mut b = 0i32;
            for dy in 0..2 {
                for dx in 0..2 {
                    let index = ((row + dy) * width + col + dx) * 4;
                    b += bgra[index] as i32;
                    g += bgra[index + 1] as i32;
                    r += bgra[index + 2] as i32;
                }
            }
            let r = r / 4;
            let g = g / 4;
            let b = b / 4;
            let u = 128 + ((-26 * r - 87 * g + 112 * b + 128) >> 8);
            let v = 128 + ((112 * r - 102 * g - 10 * b + 128) >> 8);
            let target = (row / 2) * width + col;
            chroma[target] = u.clamp(0, 255) as u8;
            chroma[target + 1] = v.clamp(0, 255) as u8;
        }
    }
}

fn starts_annex_b(data: &[u8]) -> bool {
    data.starts_with(&[0, 0, 0, 1]) || data.starts_with(&[0, 0, 1])
}

fn avcc_to_annexb(data: &[u8]) -> Vec<u8> {
    if starts_annex_b(data) {
        return data.to_vec();
    }
    let mut output = Vec::with_capacity(data.len() + 16);
    let mut offset = 0;
    while offset + 4 <= data.len() {
        let length = u32::from_be_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]) as usize;
        offset += 4;
        if length == 0 || offset + length > data.len() {
            return data.to_vec();
        }
        output.extend_from_slice(&[0, 0, 0, 1]);
        output.extend_from_slice(&data[offset..offset + length]);
        offset += length;
    }
    if offset == data.len() {
        output
    } else {
        data.to_vec()
    }
}

fn nal_summary(data: &[u8]) -> (u16, bool, u16) {
    let mut nals = 0u16;
    let mut idr = false;
    let mut slices = 0u16;
    let mut index = 0;
    while index + 3 < data.len() {
        if data[index] == 0 && data[index + 1] == 0 {
            let start = if data[index + 2] == 1 {
                index + 3
            } else if data[index + 2] == 0 && data[index + 3] == 1 {
                index + 4
            } else {
                index += 1;
                continue;
            };
            if start < data.len() {
                let nal_type = data[start] & 0x1f;
                nals = nals.saturating_add(1);
                if nal_type == 5 {
                    idr = true;
                }
                if nal_type == 1 || nal_type == 5 {
                    slices = slices.saturating_add(1);
                }
            }
            index = start;
        } else {
            index += 1;
        }
    }
    (nals, idr, slices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avcc_is_converted_every_time() {
        // Two AVCC length-prefixed NALs: an IDR slice and an SEI.
        let avcc = [0, 0, 0, 3, 0x65, 0x88, 0x84, 0, 0, 0, 2, 0x06, 0x05];
        let annex = avcc_to_annexb(&avcc);
        assert!(starts_annex_b(&annex));
        assert_eq!(nal_summary(&annex), (2, true, 1));
        // The same conversion applied to a second sample must also succeed.
        assert_eq!(avcc_to_annexb(&avcc), annex);
    }
}
