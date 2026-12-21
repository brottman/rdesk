//! Direct viewer runtime for rDesk.
//!
//! It opens the normal rDesk encrypted connection (TCP or relay) and streams
//! JPEG frames and input commands directly over channels to the rDesk UI.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use openh264::decoder::Decoder;
use openh264::formats::YUVSource;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::{interval, timeout};
use tokio_util::sync::CancellationToken;

use rdesk_core::crypto::{self, ChannelCrypto, KIND_FRAME, KIND_JSON, KIND_VIDEO};
use rdesk_core::io::BoxedIo;
use rdesk_core::protocol::{
    CaptureSettings, ClientMsg, DisplayInfo, FileEntry, Mods, ServerMsg, VIDEO_FLAG_KEYFRAME,
    VIDEO_HEADER_LEN, VIDEO_MAGIC,
};
use rdesk_core::relay::{self, RelayDevice};
use rdesk_core::{discovery, util};

use crate::buffers::BufferPool;
use crate::config::Config;

#[derive(Debug, Clone)]
pub struct ContactInfo {
    pub host_id: String,
    pub hostname: String,
    pub address: String,
    pub mac: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ViewerHello {
    pub host_id: String,
    pub hostname: String,
    pub width: u32,
    pub height: u32,
    pub monitor: String,
    pub session_id: String,
    pub host_version: String,
    pub input_enabled: bool,
    pub shell: String,
    pub resume_token: String,
    pub peer_addr: String,
    pub fit_display: bool,
    pub secure_login: bool,
    pub sas: bool,
    pub clipboard: bool,
    pub file_transfer_v2: bool,
    pub file_transfer_v3: bool,
    pub tools: bool,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct VideoQueueMetrics {
    pub queue_drops: u64,
    pub resyncs: u64,
    pub keyframe_requests: u64,
}

#[derive(Debug)]
pub enum ViewerEvent {
    ApprovalCode(String),
    Hello(ViewerHello),
    Frame(Vec<u8>),
    VideoFrame {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        decode_ms: f32,
    },
    VideoQueue(VideoQueueMetrics),
    VideoMode {
        enabled: bool,
        codec: String,
        width: u32,
        height: u32,
        generation: u16,
    },
    VideoFailed(String),
    RemoteUpdateResult {
        ok: bool,
        message: String,
    },
    StreamMode(bool),
    CursorMode(bool),
    Cursor(String),
    Clipboard(String),
    Stats {
        fps: f32,
        kbps: f32,
        width: u32,
        height: u32,
        input_enabled: bool,
        capture_ms: f32,
        encode_ms: f32,
        secure: bool,
    },
    Latency(u64),
    InputState(bool),
    Displays(Vec<DisplayInfo>, usize),
    ShellStarted(String),
    ShellOutput(String),
    ShellExited(String),
    FileList {
        path: String,
        home: String,
        drives: Vec<String>,
        entries: Vec<FileEntry>,
        error: String,
    },
    FileStart {
        transfer_id: u64,
        name: String,
        size: u64,
    },
    FileChunk {
        transfer_id: u64,
        data: String,
    },
    FileChunks {
        transfer_id: u64,
        chunks: Vec<String>,
    },
    FileDone {
        transfer_id: u64,
        error: String,
    },
    FileOpDone(String),
    Info(String),
    Error(String),
    Closed(String),
}

#[derive(Clone)]
struct EventSender {
    tx: mpsc::UnboundedSender<ViewerEvent>,
    ctx: Option<egui::Context>,
}

impl EventSender {
    /// Send an event and wake the egui UI immediately so the app can process
    /// it without waiting for a periodic repaint tick.
    fn send(&self, event: ViewerEvent) -> bool {
        let sent = self.tx.send(event).is_ok();
        if sent {
            if let Some(ctx) = self.ctx.as_ref() {
                ctx.request_repaint();
            }
        }
        sent
    }
}

#[derive(Debug, PartialEq, Eq)]
enum VideoJob {
    Mode {
        enabled: bool,
        codec: String,
        width: u32,
        height: u32,
        generation: u16,
    },
    Frame(Vec<u8>),
    /// Discard reference state and wait for the next keyframe.
    Resync,
}

struct VideoQueueState {
    jobs: VecDeque<VideoJob>,
    closed: bool,
}

/// Bounded H.264 job mailbox. Control messages (mode changes/resync) always
/// fit; video frames are capped so a slow decoder applies backpressure by
/// dropping queued deltas and waiting for a fresh keyframe.
struct VideoQueue {
    state: Mutex<VideoQueueState>,
    wake: Condvar,
}

impl VideoQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(VideoQueueState {
                jobs: VecDeque::new(),
                closed: false,
            }),
            wake: Condvar::new(),
        }
    }

    fn push_control(&self, job: VideoJob) {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        if state.closed {
            return;
        }
        state.jobs.push_back(job);
        self.wake.notify_one();
    }

    fn push_frame(&self, job: VideoJob, limit: usize) -> Result<(), VideoJob> {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        if state.closed {
            return Err(job);
        }
        let frames = state
            .jobs
            .iter()
            .filter(|queued| matches!(queued, VideoJob::Frame(_)))
            .count();
        if frames >= limit {
            return Err(job);
        }
        state.jobs.push_back(job);
        self.wake.notify_one();
        Ok(())
    }

    fn clear_frames(&self) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        let before = state.jobs.len();
        state
            .jobs
            .retain(|queued| !matches!(queued, VideoJob::Frame(_)));
        before - state.jobs.len()
    }

    fn pop(&self) -> Option<VideoJob> {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        loop {
            if let Some(job) = state.jobs.pop_front() {
                return Some(job);
            }
            if state.closed {
                return None;
            }
            state = self.wake.wait(state).unwrap_or_else(|err| err.into_inner());
        }
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        state.closed = true;
        state.jobs.clear();
        self.wake.notify_all();
    }
}

#[derive(Default)]
struct VideoReaderState {
    /// Waiting for the next keyframe after a queue overflow or reference gap.
    resync_waiting: bool,
    metrics: VideoQueueMetrics,
}

/// Feed one H.264 record into the bounded decoder mailbox. Returns whether a
/// fresh keyframe was requested and whether the diagnostic counters changed.
fn queue_video_record(
    queue: &VideoQueue,
    data: Vec<u8>,
    state: &mut VideoReaderState,
    limit: usize,
) -> (bool, bool) {
    let is_keyframe = data.len() >= 5 && data[4] & VIDEO_FLAG_KEYFRAME != 0;
    if state.resync_waiting && !is_keyframe {
        state.metrics.queue_drops = state.metrics.queue_drops.saturating_add(1);
        return (false, true);
    }
    if is_keyframe {
        state.resync_waiting = false;
    }
    if let Err(VideoJob::Frame(data)) = queue.push_frame(VideoJob::Frame(data), limit) {
        let cleared = queue.clear_frames();
        queue.push_control(VideoJob::Resync);
        state.metrics.resyncs = state.metrics.resyncs.saturating_add(1);
        if is_keyframe {
            state.resync_waiting = false;
            state.metrics.queue_drops =
                state.metrics.queue_drops.saturating_add(cleared as u64);
            let _ = queue.push_frame(VideoJob::Frame(data), limit);
            return (false, true);
        }
        state.metrics.queue_drops = state
            .metrics
            .queue_drops
            .saturating_add(cleared as u64 + 1);
        state.resync_waiting = true;
        state.metrics.keyframe_requests = state.metrics.keyframe_requests.saturating_add(1);
        return (true, true);
    }
    (false, false)
}

pub enum ViewerCommand {
    Message(ClientMsg),
    /// A flow-controlled upload message; the writer releases one gate slot once
    /// the record has been written to the encrypted stream.
    Gated(ClientMsg),
    PasswordProof(String),
}

struct FlowGate {
    state: Mutex<(usize, bool)>,
    wake: Condvar,
}

impl FlowGate {
    fn new(permits: usize) -> Self {
        Self {
            state: Mutex::new((permits, false)),
            wake: Condvar::new(),
        }
    }

    fn acquire(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        loop {
            if state.1 {
                return false;
            }
            if state.0 > 0 {
                state.0 -= 1;
                return true;
            }
            state = self.wake.wait(state).unwrap_or_else(|err| err.into_inner());
        }
    }

    fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        state.0 += 1;
        self.wake.notify_one();
    }

    fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        state.1 = true;
        self.wake.notify_all();
    }
}

/// Cloneable sender for background upload threads. Chunks are gated so a fast
/// local disk cannot queue an unbounded amount of encoded data in memory.
#[derive(Clone)]
pub struct UploadHandle {
    commands: mpsc::UnboundedSender<ViewerCommand>,
    gate: Arc<FlowGate>,
}

impl UploadHandle {
    pub fn send(&self, msg: ClientMsg) -> bool {
        self.commands.send(ViewerCommand::Message(msg)).is_ok()
    }

    pub fn send_upload(&self, msg: ClientMsg) -> bool {
        if !self.gate.acquire() {
            return false;
        }
        if self.commands.send(ViewerCommand::Gated(msg)).is_err() {
            self.gate.release();
            false
        } else {
            true
        }
    }
}

pub struct ViewerHandle {
    cancel: CancellationToken,
    commands: mpsc::UnboundedSender<ViewerCommand>,
    gate: Arc<FlowGate>,
    buffer_pool: Arc<BufferPool>,
}

impl ViewerHandle {
    pub fn send(&self, msg: ClientMsg) {
        let _ = self.commands.send(ViewerCommand::Message(msg));
    }

    pub fn send_password_proof(&self, password: String) {
        let _ = self.commands.send(ViewerCommand::PasswordProof(password));
    }

    pub fn upload_handle(&self) -> UploadHandle {
        UploadHandle {
            commands: self.commands.clone(),
            gate: self.gate.clone(),
        }
    }

    pub fn buffer_pool(&self) -> Arc<BufferPool> {
        self.buffer_pool.clone()
    }

    pub fn stop(&mut self) {
        self.cancel.cancel();
    }
}

impl Drop for ViewerHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn viewer_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let workers = std::thread::available_parallelism()
                .map(|count| count.get().clamp(2, 4))
                .unwrap_or(2);
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(workers)
                .thread_name("rdesk-viewer")
                .enable_all()
                .build()
                .map_err(|err| format!("could not start the viewer runtime: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[allow(clippy::too_many_arguments)]
pub fn start(
    target: String,
    password: String,
    config: Config,
    resume_token: Option<String>,
    tools_only: bool,
    view_only: bool,
    background: bool,
    wake: Option<egui::Context>,
    buffer_pool: Option<Arc<BufferPool>>,
) -> (ViewerHandle, mpsc::UnboundedReceiver<ViewerEvent>) {
    let buffer_pool = buffer_pool.unwrap_or_else(|| Arc::new(BufferPool::new()));
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let events = EventSender {
        tx: event_tx,
        ctx: wake,
    };
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let gate = Arc::new(FlowGate::new(4));
    let thread_cancel = cancel.clone();
    let spawn_gate = gate.clone();
    match viewer_runtime() {
        Ok(runtime) => {
            let task_events = events.clone();
            let task_pool = buffer_pool.clone();
            runtime.spawn(async move {
                let result = run_viewer(
                    &target,
                    &password,
                    &config,
                    resume_token.as_deref(),
                    tools_only,
                    view_only,
                    background,
                    command_rx,
                    task_events.clone(),
                    thread_cancel.clone(),
                    spawn_gate.clone(),
                    task_pool,
                )
                .await;
                if !thread_cancel.is_cancelled() {
                    match result {
                        Ok(()) => {
                            task_events.send(ViewerEvent::Closed("Disconnected".to_string()));
                        }
                        Err(err) => {
                            task_events.send(ViewerEvent::Error(err));
                            task_events.send(ViewerEvent::Closed(
                                "Connection ended".to_string(),
                            ));
                        }
                    }
                }
                spawn_gate.close();
            });
        }
        Err(err) => {
            spawn_gate.close();
            events.send(ViewerEvent::Error(err));
            events.send(ViewerEvent::Closed("Connection ended".to_string()));
        }
    }
    (
        ViewerHandle {
            cancel,
            commands: command_tx,
            gate,
            buffer_pool,
        },
        event_rx,
    )
}

struct H264Decoder {
    decoder: Decoder,
    generation: u16,
    awaiting_keyframe: bool,
}

fn new_h264_decoder(generation: u16) -> Result<H264Decoder, String> {
    let decoder = Decoder::new().map_err(|err| format!("Could not start H.264 decoder: {err}"))?;
    Ok(H264Decoder {
        decoder,
        generation,
        awaiting_keyframe: true,
    })
}

fn decode_h264_record(
    state: &mut H264Decoder,
    data: &[u8],
    buffer_pool: &BufferPool,
) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
    if data.len() < VIDEO_HEADER_LEN {
        return Ok(None);
    }
    let magic = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    if magic != VIDEO_MAGIC {
        return Ok(None);
    }
    let keyframe = data[4] & VIDEO_FLAG_KEYFRAME != 0;
    let generation = u16::from_be_bytes([data[14], data[15]]);
    if generation != state.generation {
        return Ok(None);
    }
    if state.awaiting_keyframe && !keyframe {
        return Ok(None);
    }
    if keyframe {
        state.awaiting_keyframe = false;
    }
    let payload = &data[VIDEO_HEADER_LEN..];
    match state.decoder.decode(payload) {
        Ok(Some(yuv)) => {
            let (width, height) = yuv.dimensions();
            let mut rgba = buffer_pool.take(width * height * 4);
            yuv.write_rgba8(&mut rgba);
            Ok(Some((width as u32, height as u32, rgba)))
        }
        Ok(None) => Ok(None),
        Err(err) => Err(format!("H.264 decode failed: {err}")),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_viewer(
    target: &str,
    password: &str,
    config: &Config,
    resume_token: Option<&str>,
    tools_only: bool,
    view_only: bool,
    background: bool,
    mut commands: mpsc::UnboundedReceiver<ViewerCommand>,
    events: EventSender,
    cancel: CancellationToken,
    gate: Arc<FlowGate>,
    buffer_pool: Arc<BufferPool>,
) -> Result<(), String> {
    let mut on_approval_code = |code| {
        let _ = events.send(ViewerEvent::ApprovalCode(code));
    };
    let connection = {
        let mut open = async |resume: Option<&str>| {
            open_viewer_connection(
                target,
                password,
                config,
                &mut on_approval_code,
                resume,
                Some(&mut commands),
            )
            .await
        };
        if let Some(token) = resume_token
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            match open(Some(token)).await {
                Ok(connection) => connection,
                Err(OpenFailure::ResumeRejected) => {
                    open(None).await.map_err(OpenFailure::message)?
                }
                Err(failure) => return Err(failure.message()),
            }
        } else {
            open(None).await.map_err(OpenFailure::message)?
        }
    };
    let ViewerConnection {
        mut reader,
        mut writer,
        channel,
        hello,
    } = connection;
    if tools_only && !hello.tools {
        return Err(
            "This host does not support sessionless CLI/file connections. Update rDesk on the remote machine."
                .to_string(),
        );
    }
    let _ = events.send(ViewerEvent::Hello(hello.clone()));
    let _ = events.send(ViewerEvent::InputState(hello.input_enabled));

    let settings = CaptureSettings::preset(&config.viewer_preset);
    let quality = match config.viewer_preset.as_str() {
        "speed" => 52,
        "quality" => 80,
        _ => 62,
    };
    let max_width = match config.viewer_preset.as_str() {
        "quality" => 1920,
        _ => 1600,
    };
    let local_name = util::sanitize_label(&util::hostname(), 64);
    if tools_only {
        write_client_message(&mut writer, &channel, &ClientMsg::OpenTools).await?;
        // Newer hosts read the name out of Start for the host banner; older
        // hosts ignore Start in a tools session.
        let start = ClientMsg::Start {
            fps: settings.fps,
            quality,
            max_width,
            name: local_name,
            cursor: true,
            partial: true,
            video: false,
            file_v2: true,
            file_v3: hello.file_transfer_v3,
            view_only: false,
        };
        write_client_message(&mut writer, &channel, &start).await?;
    } else {
        let start = ClientMsg::Start {
            // Background tabs only need occasional screen updates; the active
            // tab restores the full preset rate when selected.
            fps: if background { 5 } else { settings.fps },
            quality,
            max_width,
            name: local_name,
            cursor: true,
            partial: true,
            video: true,
            file_v2: true,
            file_v3: hello.file_transfer_v3,
            view_only,
        };
        write_client_message(&mut writer, &channel, &start).await?;
    }

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel::<ViewerCommand>();
    let (video_queue, video_worker) = if tools_only {
        (None, None)
    } else {
        let queue = Arc::new(VideoQueue::new());
        let worker_events = events.clone();
        let worker_queue = queue.clone();
        let worker_pool = buffer_pool.clone();
        let worker = std::thread::Builder::new()
            .name("rdesk-video-decode".to_string())
            .spawn(move || {
                let mut decoder: Option<H264Decoder> = None;
                while let Some(job) = worker_queue.pop() {
                    match job {
                        VideoJob::Mode {
                            enabled,
                            codec,
                            width,
                            height,
                            generation,
                        } => {
                            if enabled {
                                match new_h264_decoder(generation) {
                                    Ok(next) => decoder = Some(next),
                                    Err(err) => {
                                        decoder = None;
                                        let _ = worker_events
                                            .send(ViewerEvent::VideoFailed(err));
                                    }
                                }
                            } else {
                                decoder = None;
                            }
                            let _ = worker_events.send(ViewerEvent::VideoMode {
                                enabled,
                                codec,
                                width,
                                height,
                                generation,
                            });
                        }
                        VideoJob::Frame(data) => {
                            let Some(state) = decoder.as_mut() else {
                                continue;
                            };
                            let started = Instant::now();
                            let result = decode_h264_record(state, &data, &worker_pool);
                            let decode_ms = started.elapsed().as_secs_f32() * 1000.0;
                            match result {
                                Ok(Some((width, height, rgba))) => {
                                    let _ = worker_events.send(ViewerEvent::VideoFrame {
                                        width,
                                        height,
                                        rgba,
                                        decode_ms,
                                    });
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    decoder = None;
                                    let _ = worker_events
                                        .send(ViewerEvent::VideoFailed(err));
                                }
                            }
                        }
                        VideoJob::Resync => {
                            if let Some(state) = decoder.as_mut() {
                                state.awaiting_keyframe = true;
                            }
                        }
                    }
                }
            })
            .ok();
        if worker.is_some() {
            (Some(queue), worker)
        } else {
            (None, None)
        }
    };

    let reader_crypto = channel.clone();
    let reader_events = events.clone();
    let reader_cancel = cancel.clone();
    let reader_queue = video_queue.clone();
    let reader_internal = internal_tx;
    let read_task = tokio::spawn(async move {
        let mut video_state = VideoReaderState::default();
        loop {
            tokio::select! {
                _ = reader_cancel.cancelled() => break,
                result = crypto::read_record(&mut reader, &reader_crypto) => {
                    match result {
                        Ok((kind, data)) => {
                            if kind == KIND_FRAME {
                                let _ = reader_events.send(ViewerEvent::Frame(data));
                            } else if kind == KIND_VIDEO {
                                if let Some(queue) = reader_queue.as_ref() {
                                    let (request_keyframe, metrics_changed) = queue_video_record(
                                        queue,
                                        data,
                                        &mut video_state,
                                        8,
                                    );
                                    if request_keyframe {
                                        let _ = reader_internal.send(
                                            ViewerCommand::Message(
                                                ClientMsg::RequestKeyframe,
                                            ),
                                        );
                                    }
                                    if metrics_changed {
                                        let _ = reader_events
                                            .send(ViewerEvent::VideoQueue(video_state.metrics));
                                    }
                                }
                            } else if kind == KIND_JSON {
                                let msg = match serde_json::from_slice::<ServerMsg>(&data) {
                                    Ok(msg) => msg,
                                    Err(_) => continue,
                                };
                                match msg {
                                    ServerMsg::Hello { .. } => {}
                                    ServerMsg::Stats {
                                        fps,
                                        kbps,
                                        width,
                                        height,
                                        input_enabled,
                                        capture_ms,
                                        encode_ms,
                                        secure,
                                    } => {
                                        let _ = reader_events.send(ViewerEvent::Stats {
                                            fps,
                                            kbps,
                                            width,
                                            height,
                                            input_enabled,
                                            capture_ms,
                                            encode_ms,
                                            secure,
                                        });
                                    }
                                    ServerMsg::Pong { t } => {
                                        let _ = reader_events.send(ViewerEvent::Latency(
                                            util::now_ms().saturating_sub(t),
                                        ));
                                    }
                                    ServerMsg::InputState { enabled } => {
                                        let _ = reader_events.send(ViewerEvent::InputState(enabled));
                                    }
                                    ServerMsg::StreamMode { partial } => {
                                        let _ = reader_events.send(ViewerEvent::StreamMode(partial));
                                    }
                                    ServerMsg::CursorMode { enabled } => {
                                        let _ = reader_events.send(ViewerEvent::CursorMode(enabled));
                                    }
                                    ServerMsg::Cursor { shape } => {
                                        let _ = reader_events.send(ViewerEvent::Cursor(shape));
                                    }
                                    ServerMsg::VideoMode {
                                        enabled,
                                        codec,
                                        width,
                                        height,
                                        generation,
                                    } => {
                                        if let Some(queue) = reader_queue.as_ref() {
                                            video_state.resync_waiting = false;
                                            queue.push_control(VideoJob::Mode {
                                                enabled,
                                                codec,
                                                width,
                                                height,
                                                generation,
                                            });
                                        } else {
                                            let _ = reader_events.send(ViewerEvent::VideoMode {
                                                enabled,
                                                codec,
                                                width,
                                                height,
                                                generation,
                                            });
                                        }
                                    }
                                    ServerMsg::Displays { displays, selected } => {
                                        let _ = reader_events.send(ViewerEvent::Displays(displays, selected));
                                    }
                                    ServerMsg::Clipboard { text } => {
                                        let _ = reader_events.send(ViewerEvent::Clipboard(text));
                                    }
                                    ServerMsg::ShellStarted { shell } => {
                                        let _ = reader_events.send(ViewerEvent::ShellStarted(shell));
                                    }
                                    ServerMsg::ShellOutput { data } => {
                                        let _ = reader_events.send(ViewerEvent::ShellOutput(data));
                                    }
                                    ServerMsg::ShellExited { message } => {
                                        let _ = reader_events.send(ViewerEvent::ShellExited(message));
                                    }
                                    ServerMsg::FileList {
                                        path,
                                        home,
                                        drives,
                                        entries,
                                        error,
                                    } => {
                                        let _ = reader_events.send(ViewerEvent::FileList {
                                            path,
                                            home,
                                            drives,
                                            entries,
                                            error,
                                        });
                                    }
                                    ServerMsg::FileStart {
                                        transfer_id,
                                        name,
                                        size,
                                    } => {
                                        let _ = reader_events.send(ViewerEvent::FileStart {
                                            transfer_id,
                                            name,
                                            size,
                                        });
                                    }
                                    ServerMsg::FileChunk { transfer_id, data } => {
                                        let _ = reader_events.send(ViewerEvent::FileChunk {
                                            transfer_id,
                                            data,
                                        });
                                    }
                                    ServerMsg::FileChunks { transfer_id, chunks } => {
                                        let _ = reader_events.send(ViewerEvent::FileChunks {
                                            transfer_id,
                                            chunks,
                                        });
                                    }
                                    ServerMsg::FileDone { transfer_id, error } => {
                                        let _ = reader_events.send(ViewerEvent::FileDone {
                                            transfer_id,
                                            error,
                                        });
                                    }
                                    ServerMsg::FileOpDone { error } => {
                                        let _ = reader_events.send(ViewerEvent::FileOpDone(error));
                                    }
                                    ServerMsg::Info { message } => {
                                        let _ = reader_events.send(ViewerEvent::Info(message));
                                    }
                                    ServerMsg::Error { message } => {
                                        let _ = reader_events.send(ViewerEvent::Error(message));
                                    }
                                    ServerMsg::Bye { reason } => {
                                        let _ = reader_events.send(ViewerEvent::Closed(reason));
                                        break;
                                    }
                                    ServerMsg::UpdateResult { ok, message } => {
                                        let _ = reader_events.send(ViewerEvent::RemoteUpdateResult {
                                            ok,
                                            message,
                                        });
                                    }
                                    ServerMsg::RestartResult { ok: false, message }
                                    | ServerMsg::WindowsUpdateResult { ok: false, message } => {
                                        let _ = reader_events.send(ViewerEvent::Error(message));
                                    }
                                    ServerMsg::RestartResult { .. }
                                    | ServerMsg::WindowsUpdateResult { .. }
                                    | ServerMsg::AccessDecision { .. }
                                    | ServerMsg::Unknown => {}
                                }
                            }
                        }
                        Err(crypto::CryptoError::Io(err)) => {
                            let _ = reader_events.send(ViewerEvent::Closed(format!("Connection closed: {err}")));
                            break;
                        }
                        Err(err) => {
                            let _ = reader_events.send(ViewerEvent::Error(format!("Viewer stream failed: {err}")));
                            let _ = reader_events.send(ViewerEvent::Closed("Connection ended".to_string()));
                            break;
                        }
                    }
                }
            }
        }
    });

    let writer_crypto = channel.clone();
    let writer_cancel = cancel.clone();
    let writer_events = events.clone();
    let writer_gate = gate.clone();
    let write_task = tokio::spawn(async move {
        let mut ping = interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                _ = writer_cancel.cancelled() => break,
                command = commands.recv() => {
                    let Some(command) = command else { break };
                    let (msg, gated) = match command {
                        ViewerCommand::Message(msg) => (msg, false),
                        ViewerCommand::Gated(msg) => (msg, true),
                        ViewerCommand::PasswordProof(_) => continue,
                    };
                    let result = write_client_message(&mut writer, &writer_crypto, &msg).await;
                    if gated {
                        writer_gate.release();
                    }
                    if let Err(err) = result {
                        let _ = writer_events.send(ViewerEvent::Error(format!("Could not send input: {err}")));
                        break;
                    }
                }
                command = internal_rx.recv() => {
                    let Some(ViewerCommand::Message(msg)) = command else { break };
                    if write_client_message(&mut writer, &writer_crypto, &msg).await.is_err() {
                        break;
                    }
                }
                _ = ping.tick() => {
                    let ping = ClientMsg::Ping { stamp: util::now_ms() };
                    if write_client_message(&mut writer, &writer_crypto, &ping).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    tokio::select! {
        _ = cancel.cancelled() => {}
        _ = read_task => {}
        _ = write_task => {}
    }
    if let Some(queue) = video_queue {
        queue.close();
    }
    if let Some(worker) = video_worker {
        let _ = worker.join();
    }
    gate.close();
    Ok(())
}

struct ViewerConnection {
    reader: ReadHalf<BoxedIo>,
    writer: WriteHalf<BoxedIo>,
    channel: ChannelCrypto,
    hello: ViewerHello,
}

enum OpenFailure {
    ResumeRejected,
    Failed(String),
}

impl OpenFailure {
    fn message(self) -> String {
        match self {
            Self::ResumeRejected => "The session could not be resumed".to_string(),
            Self::Failed(message) => message,
        }
    }
}

async fn wait_for_approval(
    mut reader: ReadHalf<BoxedIo>,
    mut writer: WriteHalf<BoxedIo>,
    channel: &ChannelCrypto,
    intro: &crypto::Intro,
    commands: &mut mpsc::UnboundedReceiver<ViewerCommand>,
) -> Result<(ReadHalf<BoxedIo>, WriteHalf<BoxedIo>, ServerMsg), OpenFailure> {
    let read_channel = channel.clone();
    let mut task = tokio::spawn(async move {
        let result = read_json_message(&mut reader, &read_channel).await;
        (reader, result)
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(70);
    loop {
        tokio::select! {
            result = &mut task => {
                let (reader, result) = result.map_err(|err| {
                    OpenFailure::Failed(format!("The access request stopped unexpectedly: {err}"))
                })?;
                let decision = result.map_err(OpenFailure::Failed)?;
                return Ok((reader, writer, decision));
            }
            command = commands.recv() => {
                match command {
                    Some(ViewerCommand::PasswordProof(password)) => {
                        let proof = BASE64.encode(crypto::password_proof(&password, intro));
                        let message = ClientMsg::PasswordProof { proof };
                        write_client_message(&mut writer, channel, &message)
                            .await
                            .map_err(OpenFailure::Failed)?;
                    }
                    Some(ViewerCommand::Message(_) | ViewerCommand::Gated(_)) => {}
                    None => {
                        task.abort();
                        return Err(OpenFailure::Failed("Connection canceled".to_string()));
                    }
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                task.abort();
                return Err(OpenFailure::Failed(
                    "The target did not answer the access request in time".to_string(),
                ));
            }
        }
    }
}

/// Resolve and open a normal encrypted host connection, including password or
/// approval authentication and the host greeting. Shared by the live viewer
/// and sessionless commands such as remote update.
async fn open_viewer_connection(
    target: &str,
    password: &str,
    config: &Config,
    on_approval_code: &mut impl FnMut(String),
    resume_token: Option<&str>,
    commands: Option<&mut mpsc::UnboundedReceiver<ViewerCommand>>,
) -> Result<ViewerConnection, OpenFailure> {
    let (io, peer_label) = resolve_and_connect(target, config)
        .await
        .map_err(OpenFailure::Failed)?;
    let (mut reader, mut writer) = tokio::io::split(io);

    let intro = timeout(Duration::from_secs(8), crypto::read_intro(&mut reader))
        .await
        .map_err(|_| OpenFailure::Failed("Remote device did not answer in time".to_string()))?
        .map_err(|err| OpenFailure::Failed(format!("Remote device intro failed: {err}")))?;

    let key = if let Some(token) = resume_token
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        match timeout(
            Duration::from_secs(12),
            crypto::resume_viewer_finish(&mut reader, &mut writer, &intro, token),
        )
        .await
        {
            Ok(Ok(key)) => key,
            Ok(Err(crypto::CryptoError::Authentication)) => {
                return Err(OpenFailure::ResumeRejected)
            }
            Ok(Err(err)) => {
                return Err(OpenFailure::Failed(format!(
                    "Could not resume the remote session: {err}"
                )));
            }
            Err(_) => {
                return Err(OpenFailure::Failed("Session resume timed out".to_string()));
            }
        }
    } else if password.is_empty() {
        let keys = timeout(
            Duration::from_secs(12),
            crypto::approval_viewer_finish(&mut reader, &mut writer, &intro),
        )
        .await
        .map_err(|_| OpenFailure::Failed("Approval key exchange timed out".to_string()))?
        .map_err(|err| {
            OpenFailure::Failed(format!("Could not establish the approval channel: {err}"))
        })?;
        let channel = ChannelCrypto::new(&keys.key);
        on_approval_code(keys.code.clone());
        let request = ClientMsg::RequestAccess {
            name: util::sanitize_label(&util::hostname(), 64),
            password_proof: None,
        };
        write_client_message(&mut writer, &channel, &request)
            .await
            .map_err(OpenFailure::Failed)?;
        let decision = if let Some(commands) = commands {
            let (reader_back, writer_back, decision) =
                wait_for_approval(reader, writer, &channel, &intro, commands).await?;
            reader = reader_back;
            writer = writer_back;
            decision
        } else {
            let decision = timeout(
                Duration::from_secs(70),
                read_json_message(&mut reader, &channel),
            )
            .await
            .map_err(|_| {
                OpenFailure::Failed(
                    "The target did not answer the access request in time".to_string(),
                )
            })?
            .map_err(OpenFailure::Failed)?;
            decision
        };
        match decision {
            ServerMsg::AccessDecision { accepted: true, .. } => {}
            ServerMsg::AccessDecision {
                accepted: false,
                reason,
            } => {
                return Err(OpenFailure::Failed(if reason.is_empty() {
                    "The target machine declined the connection".to_string()
                } else {
                    reason
                }));
            }
            other => {
                return Err(OpenFailure::Failed(format!(
                    "Remote device sent an unexpected response: {}",
                    server_message_label(&other)
                )));
            }
        }
        keys.key
    } else {
        timeout(
            Duration::from_secs(12),
            crypto::password_viewer_finish(&mut writer, password, &intro),
        )
        .await
        .map_err(|_| OpenFailure::Failed("Authentication timed out".to_string()))?
        .map_err(|err| {
            OpenFailure::Failed(format!(
                "Could not authenticate with the remote device: {err}"
            ))
        })?
    };

    let channel = ChannelCrypto::new(&key);
    let hello_msg = timeout(
        Duration::from_secs(8),
        read_json_message(&mut reader, &channel),
    )
    .await
    .map_err(|_| OpenFailure::Failed("Remote device did not send a greeting in time".to_string()))?
    .map_err(OpenFailure::Failed)?;
    let hello = match hello_msg {
        ServerMsg::Hello {
            host_id,
            hostname,
            width,
            height,
            monitor,
            session_id,
            input_enabled,
            fit_display,
            secure_login,
            sas,
            clipboard,
            host_version,
            resume_token,
            file_transfer_v2,
            file_transfer_v3,
            shell,
            tools,
            ..
        } => ViewerHello {
            host_id: if host_id.is_empty() {
                target.to_string()
            } else {
                host_id
            },
            hostname,
            width,
            height,
            monitor,
            session_id,
            host_version,
            input_enabled,
            shell,
            resume_token,
            peer_addr: peer_label,
            fit_display,
            secure_login,
            sas,
            clipboard,
            file_transfer_v2,
            file_transfer_v3,
            tools,
        },
        other => {
            return Err(OpenFailure::Failed(format!(
                "Remote device sent an unexpected greeting: {}",
                server_message_label(&other)
            )));
        }
    };

    Ok(ViewerConnection {
        reader,
        writer,
        channel,
        hello,
    })
}

/// Resolve a host and confirm that it answers as an rDesk host without
/// authenticating. Used to fill in a pending connection tab before asking for
/// a password or approval.
pub async fn contact(target: &str, config: &Config) -> Result<ContactInfo, String> {
    let raw = util::sanitize_target(target)
        .ok_or_else(|| "Enter a valid device ID or address".to_string())?;
    if let Some(rest) = raw.strip_prefix("relay:") {
        let id = util::normalize_id(rest.trim())
            .ok_or_else(|| "A relay target must be a 9-digit device ID".to_string())?;
        let relay_cfg = config
            .relay()
            .ok_or_else(|| "No relay server is configured on this device".to_string())?;
        timeout(Duration::from_secs(8), relay::probe(&relay_cfg, &id))
            .await
            .map_err(|_| "The relay did not answer in time".to_string())??;
        return Ok(ContactInfo {
            host_id: id.clone(),
            hostname: String::new(),
            address: format!("relay:{id}"),
            mac: None,
        });
    }

    if let Some(id) = util::normalize_id(&raw) {
        let peers = discovery::discover(2200, config.discovery_port, Some(&config.id))
            .await
            .unwrap_or_default();
        if let Some(peer) = peers.into_iter().find(|peer| peer.id == id) {
            let addr = format!("{}:{}", peer.ip, peer.port);
            let mut stream = timeout(Duration::from_secs(5), TcpStream::connect(&addr))
                .await
                .map_err(|_| "The host did not answer in time".to_string())?
                .map_err(|err| format!("Could not connect to {addr}: {err}"))?;
            let _ = stream.set_nodelay(true);
            timeout(Duration::from_secs(6), crypto::read_intro(&mut stream))
                .await
                .map_err(|_| "The device did not answer the contact request in time".to_string())?
                .map_err(|err| format!("The device did not respond as an rDesk host: {err}"))?;
            let mac = rdesk_core::wol::lookup_mac(&addr);
            return Ok(ContactInfo {
                host_id: peer.id,
                hostname: peer.hostname,
                address: addr,
                mac,
            });
        }
        if let Some(relay_cfg) = config.relay() {
            timeout(Duration::from_secs(8), relay::probe(&relay_cfg, &id))
                .await
                .map_err(|_| "The relay did not answer in time".to_string())??;
            return Ok(ContactInfo {
                host_id: id.clone(),
                hostname: String::new(),
                address: format!("relay:{id}"),
                mac: None,
            });
        }
        return Err(
            "No host with that ID answered on the LAN and no relay is configured".to_string(),
        );
    }

    let addr = if raw.contains(':') {
        raw.clone()
    } else {
        format!("{raw}:{}", config.host_port)
    };
    let mut stream = timeout(Duration::from_secs(6), TcpStream::connect(&addr))
        .await
        .map_err(|_| "The host did not answer in time".to_string())?
        .map_err(|err| format!("Could not connect to {addr}: {err}"))?;
    let _ = stream.set_nodelay(true);
    timeout(Duration::from_secs(6), crypto::read_intro(&mut stream))
        .await
        .map_err(|_| "The device did not answer the contact request in time".to_string())?
        .map_err(|err| format!("The device did not respond as an rDesk host: {err}"))?;
    let mac = rdesk_core::wol::lookup_mac(&addr);
    Ok(ContactInfo {
        host_id: String::new(),
        hostname: String::new(),
        address: addr,
        mac,
    })
}

/// List hosts currently registered with the relay configured in settings.
pub async fn list_relay_devices(config: &Config) -> Result<Vec<RelayDevice>, String> {
    let relay_cfg = config
        .relay()
        .ok_or_else(|| "No relay server is configured on this device".to_string())?;
    relay::list_devices(&relay_cfg).await
}

async fn remote_command(
    target: &str,
    password: &str,
    config: &Config,
    mut on_approval_code: impl FnMut(String),
    command: ClientMsg,
    action: &str,
) -> Result<ServerMsg, String> {
    let ViewerConnection {
        mut reader,
        mut writer,
        channel,
        ..
    } = open_viewer_connection(target, password, config, &mut on_approval_code, None, None)
        .await
        .map_err(OpenFailure::message)?;
    write_client_message(&mut writer, &channel, &command).await?;
    timeout(
        Duration::from_secs(20),
        read_json_message(&mut reader, &channel),
    )
    .await
    .map_err(|_| format!("The host did not answer the {action} request in time"))?
    .map_err(|err| format!("Could not read the {action} answer: {err}"))
}

/// Ask a host to update immediately without opening a screen session.
pub async fn remote_update(
    target: &str,
    password: &str,
    config: &Config,
    on_approval_code: impl FnMut(String),
) -> Result<String, String> {
    let reply = remote_command(
        target,
        password,
        config,
        on_approval_code,
        ClientMsg::RemoteUpdate,
        "update",
    )
    .await?;
    match reply {
        ServerMsg::UpdateResult { ok: true, message } => Ok(if message.is_empty() {
            "Host update started".to_string()
        } else {
            message
        }),
        ServerMsg::UpdateResult { ok: false, message } => Err(if message.is_empty() {
            "The host refused the update request".to_string()
        } else {
            message
        }),
        other => Err(format!(
            "The host sent an unexpected reply: {}",
            server_message_label(&other)
        )),
    }
}

/// Ask a host to restart immediately without opening a screen session.
pub async fn remote_restart(
    target: &str,
    password: &str,
    config: &Config,
    on_approval_code: impl FnMut(String),
) -> Result<String, String> {
    let reply = remote_command(
        target,
        password,
        config,
        on_approval_code,
        ClientMsg::RemoteRestart,
        "restart",
    )
    .await?;
    match reply {
        ServerMsg::RestartResult { ok: true, message } => Ok(if message.is_empty() {
            "Machine restart requested".to_string()
        } else {
            message
        }),
        ServerMsg::RestartResult { ok: false, message } => Err(if message.is_empty() {
            "The host refused the restart request".to_string()
        } else {
            message
        }),
        other => Err(format!(
            "The host sent an unexpected reply: {}",
            server_message_label(&other)
        )),
    }
}

/// Ask a Windows host service to install Windows updates without opening a
/// screen session.
pub async fn remote_windows_update(
    target: &str,
    password: &str,
    config: &Config,
    on_approval_code: impl FnMut(String),
) -> Result<String, String> {
    let reply = remote_command(
        target,
        password,
        config,
        on_approval_code,
        ClientMsg::RemoteWindowsUpdate,
        "Windows Update",
    )
    .await?;
    match reply {
        ServerMsg::WindowsUpdateResult { ok: true, message } => Ok(if message.is_empty() {
            "Windows Update started".to_string()
        } else {
            message
        }),
        ServerMsg::WindowsUpdateResult { ok: false, message } => Err(if message.is_empty() {
            "The host refused the Windows Update request".to_string()
        } else {
            message
        }),
        other => Err(format!(
            "The host sent an unexpected reply: {}",
            server_message_label(&other)
        )),
    }
}

async fn resolve_and_connect(
    target: &str,
    config: &Config,
) -> Result<(rdesk_core::io::BoxedIo, String), String> {
    let raw = util::sanitize_target(target)
        .ok_or_else(|| "Enter a valid device ID or address".to_string())?;
    if let Some(rest) = raw.strip_prefix("relay:") {
        let id = util::normalize_id(rest.trim())
            .ok_or_else(|| "A relay target must be a 9-digit device ID".to_string())?;
        let relay_cfg = config
            .relay()
            .ok_or_else(|| "No relay server is configured on this device".to_string())?;
        let stream = timeout(Duration::from_secs(8), relay::connect(&relay_cfg, &id))
            .await
            .map_err(|_| "The relay did not answer in time".to_string())??;
        return Ok((Box::new(stream), format!("{id} via relay")));
    }

    if let Some(id) = util::normalize_id(&raw) {
        let peers = discovery::discover(2200, config.discovery_port, Some(&config.id))
            .await
            .unwrap_or_default();
        if let Some(peer) = peers.into_iter().find(|peer| peer.id == id) {
            let addr = format!("{}:{}", peer.ip, peer.port);
            let stream = timeout(Duration::from_secs(5), TcpStream::connect(&addr))
                .await
                .map_err(|_| "The host did not answer in time".to_string())?
                .map_err(|err| format!("Could not connect to {addr}: {err}"))?;
            let _ = stream.set_nodelay(true);
            return Ok((Box::new(stream), format!("{addr} ({})", peer.hostname)));
        }
        if let Some(relay_cfg) = config.relay() {
            let stream = timeout(Duration::from_secs(8), relay::connect(&relay_cfg, &id))
                .await
                .map_err(|_| "The relay did not answer in time".to_string())??;
            return Ok((Box::new(stream), format!("{id} via relay")));
        }
        return Err(
            "No host with that ID answered on the LAN and no relay is configured".to_string(),
        );
    }

    let addr = if raw.contains(':') {
        raw.clone()
    } else {
        format!("{raw}:{}", config.host_port)
    };
    let stream = timeout(Duration::from_secs(6), TcpStream::connect(&addr))
        .await
        .map_err(|_| "The host did not answer in time".to_string())?
        .map_err(|err| format!("Could not connect to {addr}: {err}"))?;
    let _ = stream.set_nodelay(true);
    Ok((Box::new(stream), addr))
}

async fn write_client_message<W>(
    writer: &mut W,
    channel: &ChannelCrypto,
    message: &ClientMsg,
) -> Result<(), String>
where
    W: AsyncWriteExt + Unpin,
{
    let data =
        serde_json::to_vec(message).map_err(|err| format!("Could not encode command: {err}"))?;
    crypto::write_record(writer, channel, KIND_JSON, &data)
        .await
        .map_err(|err| format!("Could not send command: {err}"))
}

async fn read_json_message<R>(reader: &mut R, channel: &ChannelCrypto) -> Result<ServerMsg, String>
where
    R: AsyncReadExt + Unpin,
{
    loop {
        let (kind, data) = crypto::read_record(reader, channel)
            .await
            .map_err(|err| format!("Could not read host reply: {err}"))?;
        if kind == KIND_JSON {
            return serde_json::from_slice(&data)
                .map_err(|err| format!("Invalid host message: {err}"));
        }
    }
}

fn server_message_label(message: &ServerMsg) -> &'static str {
    match message {
        ServerMsg::Hello { .. } => "hello",
        ServerMsg::Stats { .. } => "stats",
        ServerMsg::InputState { .. } => "input state",
        ServerMsg::CursorMode { .. } => "cursor mode",
        ServerMsg::StreamMode { .. } => "stream mode",
        ServerMsg::VideoMode { .. } => "video mode",
        ServerMsg::Displays { .. } => "displays",
        ServerMsg::Cursor { .. } => "cursor",
        ServerMsg::Pong { .. } => "pong",
        ServerMsg::AccessDecision { .. } => "access decision",
        ServerMsg::Info { .. } => "info",
        ServerMsg::UpdateResult { .. } => "update result",
        ServerMsg::RestartResult { .. } => "restart result",
        ServerMsg::WindowsUpdateResult { .. } => "Windows Update result",
        ServerMsg::ShellStarted { .. } => "shell started",
        ServerMsg::ShellOutput { .. } => "shell output",
        ServerMsg::ShellExited { .. } => "shell exited",
        ServerMsg::Clipboard { .. } => "clipboard",
        ServerMsg::FileList { .. } => "file list",
        ServerMsg::FileStart { .. } => "file start",
        ServerMsg::FileChunk { .. } => "file chunk",
        ServerMsg::FileChunks { .. } => "file chunks",
        ServerMsg::FileDone { .. } => "file done",
        ServerMsg::FileOpDone { .. } => "file operation",
        ServerMsg::Error { .. } => "error",
        ServerMsg::Bye { .. } => "bye",
        ServerMsg::Unknown => "unknown",
    }
}

pub fn key_mapping(key: egui::Key) -> Option<(String, String)> {
    let name = format!("{key:?}");
    let special = match key {
        egui::Key::ArrowDown => ("ArrowDown", "ArrowDown"),
        egui::Key::ArrowLeft => ("ArrowLeft", "ArrowLeft"),
        egui::Key::ArrowRight => ("ArrowRight", "ArrowRight"),
        egui::Key::ArrowUp => ("ArrowUp", "ArrowUp"),
        egui::Key::Escape => ("Escape", "Escape"),
        egui::Key::Tab => ("Tab", "Tab"),
        egui::Key::Backspace => ("Backspace", "Backspace"),
        egui::Key::Enter => ("Enter", "Enter"),
        egui::Key::Space => ("Space", " "),
        egui::Key::Insert => ("Insert", "Insert"),
        egui::Key::Delete => ("Delete", "Delete"),
        egui::Key::Home => ("Home", "Home"),
        egui::Key::End => ("End", "End"),
        egui::Key::PageUp => ("PageUp", "PageUp"),
        egui::Key::PageDown => ("PageDown", "PageDown"),
        egui::Key::Minus => ("Minus", "-"),
        egui::Key::Period => ("Period", "."),
        egui::Key::Comma => ("Comma", ","),
        egui::Key::Slash => ("Slash", "/"),
        egui::Key::Backslash => ("Backslash", "\\"),
        egui::Key::Semicolon => ("Semicolon", ";"),
        egui::Key::Quote => ("Quote", "'"),
        egui::Key::OpenBracket => ("BracketLeft", "["),
        egui::Key::CloseBracket => ("BracketRight", "]"),
        egui::Key::Equals => ("Equal", "="),
        egui::Key::Backtick => ("Backquote", "`"),
        egui::Key::ShiftLeft | egui::Key::ShiftRight => {
            let side = if key == egui::Key::ShiftLeft {
                "Left"
            } else {
                "Right"
            };
            let code = format!("Shift{side}");
            return Some((code.clone(), "Shift".to_string()));
        }
        egui::Key::ControlLeft | egui::Key::ControlRight => {
            let side = if key == egui::Key::ControlLeft {
                "Left"
            } else {
                "Right"
            };
            let code = format!("Control{side}");
            return Some((code, "Control".to_string()));
        }
        egui::Key::AltLeft | egui::Key::AltRight => {
            let side = if key == egui::Key::AltLeft {
                "Left"
            } else {
                "Right"
            };
            let code = format!("Alt{side}");
            return Some((code, "Alt".to_string()));
        }
        egui::Key::F1 => ("F1", "F1"),
        egui::Key::F2 => ("F2", "F2"),
        egui::Key::F3 => ("F3", "F3"),
        egui::Key::F4 => ("F4", "F4"),
        egui::Key::F5 => ("F5", "F5"),
        egui::Key::F6 => ("F6", "F6"),
        egui::Key::F7 => ("F7", "F7"),
        egui::Key::F8 => ("F8", "F8"),
        egui::Key::F9 => ("F9", "F9"),
        egui::Key::F10 => ("F10", "F10"),
        egui::Key::F11 => ("F11", "F11"),
        egui::Key::F12 => ("F12", "F12"),
        _ => {
            if name.len() == 1 {
                let ch = name.chars().next().unwrap();
                if ch.is_ascii_uppercase() {
                    return Some((format!("Key{ch}"), ch.to_ascii_lowercase().to_string()));
                }
                if ch.is_ascii_digit() {
                    return Some((format!("Digit{ch}"), ch.to_string()));
                }
            }
            return None;
        }
    };
    Some((special.0.to_string(), special.1.to_string()))
}

pub fn modifiers(mods: egui::Modifiers) -> Mods {
    Mods {
        ctrl: mods.ctrl,
        alt: mods.alt,
        shift: mods.shift,
        meta: mods.mac_cmd || mods.command,
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn video_record(keyframe: bool) -> Vec<u8> {
        let mut data = vec![0u8; VIDEO_HEADER_LEN];
        data[0..4].copy_from_slice(&VIDEO_MAGIC.to_be_bytes());
        data[4] = if keyframe { VIDEO_FLAG_KEYFRAME } else { 0 };
        data
    }

    #[test]
    fn queue_overflow_drops_stale_frames_and_requests_a_keyframe() {
        let queue = VideoQueue::new();
        let mut state = VideoReaderState::default();
        assert_eq!(queue_video_record(&queue, video_record(false), &mut state, 2), (false, false));
        assert_eq!(queue_video_record(&queue, video_record(false), &mut state, 2), (false, false));
        assert_eq!(queue_video_record(&queue, video_record(false), &mut state, 2), (true, true));
        assert_eq!(state.metrics.queue_drops, 3);
        assert_eq!(state.metrics.resyncs, 1);
        assert_eq!(state.metrics.keyframe_requests, 1);
        assert!(state.resync_waiting);

        // The queue was cleared and only a resync control remains.
        assert!(matches!(queue.pop(), Some(VideoJob::Resync)));

        // Deltas are dropped without requesting another keyframe.
        assert_eq!(queue_video_record(&queue, video_record(false), &mut state, 2), (false, true));
        assert_eq!(state.metrics.queue_drops, 4);
        assert_eq!(state.metrics.keyframe_requests, 1);

        // The next keyframe resumes decoding.
        assert_eq!(queue_video_record(&queue, video_record(true), &mut state, 2), (false, false));
        assert!(!state.resync_waiting);
        assert!(matches!(queue.pop(), Some(VideoJob::Frame(data)) if data[4] & VIDEO_FLAG_KEYFRAME != 0));
    }

    #[test]
    fn overflow_on_a_keyframe_keeps_the_new_keyframe() {
        let queue = VideoQueue::new();
        let mut state = VideoReaderState::default();
        assert_eq!(queue_video_record(&queue, video_record(false), &mut state, 1), (false, false));
        assert_eq!(queue_video_record(&queue, video_record(true), &mut state, 1), (false, true));
        assert_eq!(state.metrics.queue_drops, 1);
        assert_eq!(state.metrics.resyncs, 1);
        assert_eq!(state.metrics.keyframe_requests, 0);
        assert!(!state.resync_waiting);
        assert!(matches!(queue.pop(), Some(VideoJob::Resync)));
        assert!(matches!(queue.pop(), Some(VideoJob::Frame(data)) if data[4] & VIDEO_FLAG_KEYFRAME != 0));
    }

    #[test]
    fn clearing_frames_preserves_control_jobs_in_order() {
        let queue = VideoQueue::new();
        queue.push_control(VideoJob::Mode {
            enabled: true,
            codec: "h264".to_string(),
            width: 640,
            height: 360,
            generation: 1,
        });
        assert_eq!(queue.push_frame(VideoJob::Frame(video_record(false)), 4), Ok(()));
        assert_eq!(queue.push_frame(VideoJob::Frame(video_record(false)), 4), Ok(()));
        assert_eq!(queue.clear_frames(), 2);
        assert!(matches!(queue.pop(), Some(VideoJob::Mode { enabled: true, .. })));
    }
}
