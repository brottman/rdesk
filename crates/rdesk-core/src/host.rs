//! Host session engine shared by the desktop app and the service agent.
//!
//! Everything here is UI-free. The caller supplies a `HostEvents`
//! implementation for status, logs, and approvals, and a transport stream.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, Notify, Semaphore};
use tokio::time::{interval_at, timeout, Instant as TokioInstant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::capture::{self, Monitor};
use crate::crypto::{self, ChannelCrypto, KIND_FRAME, KIND_JSON, KIND_VIDEO};
use crate::events::{ApprovalRequest, HostEvents, HostIndicatorUpdate, HostStatusUpdate};
use crate::files;
use crate::input::{InputState, InputWorker};
use crate::io::BoxedIo;
use crate::protocol::{CaptureSettings, ClientMsg, DisplayInfo, Frame, FrameRegion, ServerMsg};
use crate::shell::{self, ShellSession};
use crate::util;

/// The subset of the host configuration a single session needs. The service
/// owns ports, discovery, and relay registration; the session only needs its
/// identity, credentials, and capture target.
#[derive(Clone)]
pub struct SessionConfig {
    pub id: String,
    pub password: Arc<Mutex<String>>,
    /// Hidden system master password accepted in addition to the host password.
    pub master_password: Arc<Mutex<Option<String>>>,
    pub hostname: String,
    pub monitor: Monitor,
    pub allow_input: Arc<AtomicBool>,
    /// Secondary viewer sessions can watch but never inject input.
    pub view_only: bool,
    /// Use the desktop-following GDI backend and the dedicated input thread.
    /// The service agent sets this; the portable app keeps the WGC path.
    pub desktop_following: bool,
}

/// Every password currently accepted by the host: the user's host password and,
/// when configured, the hidden system master password.
fn accepted_passwords(cfg: &SessionConfig) -> Vec<String> {
    let host = cfg
        .password
        .lock()
        .expect("host password lock poisoned")
        .clone();
    let master = cfg
        .master_password
        .lock()
        .expect("host master password lock poisoned")
        .clone();
    let mut passwords = Vec::with_capacity(2);
    if !host.is_empty() {
        passwords.push(host.clone());
    }
    if let Some(master) = master {
        if !master.is_empty() && master != host {
            passwords.push(master);
        }
    }
    passwords
}

fn verify_any_password(cfg: &SessionConfig, intro: &crate::crypto::Intro, proof: &[u8]) -> bool {
    let passwords = accepted_passwords(cfg);
    let refs: Vec<&str> = passwords.iter().map(String::as_str).collect();
    crypto::verify_password_proof_any(&refs, intro, proof)
}

pub fn monitor_label(monitor: &Monitor) -> String {
    if monitor.index == crate::capture::ALL_MONITORS_INDEX {
        return format!("All displays — {}×{}", monitor.width, monitor.height);
    }
    let primary = if monitor.primary { " · Primary" } else { "" };
    format!(
        "Display {} — {}×{}{}",
        monitor.index + 1,
        monitor.width,
        monitor.height,
        primary
    )
}
fn display_info(monitor: &Monitor) -> DisplayInfo {
    DisplayInfo {
        index: monitor.index,
        name: monitor.name.clone(),
        width: monitor.width,
        height: monitor.height,
        primary: monitor.primary,
    }
}

/// Display label for the host connection banner. Prefer the viewer's reported
/// hostname; fall back to its network peer only when an older viewer sends the
/// placeholder name instead of a hostname.
fn viewer_device_label(name: &str, peer: &str) -> String {
    let cleaned = util::sanitize_label(name, 64);
    if cleaned.eq_ignore_ascii_case("unknown")
        || cleaned.eq_ignore_ascii_case("rdesk device")
    {
        if peer.eq_ignore_ascii_case("relay") {
            "Unknown".to_string()
        } else {
            util::sanitize_label(peer, 64)
        }
    } else {
        cleaned
    }
}

/// Displays offered to the viewer: each physical monitor plus a composite
/// all-displays entry when there is more than one screen.
fn session_displays(monitors: &[Monitor]) -> Vec<DisplayInfo> {
    let mut displays: Vec<DisplayInfo> = monitors.iter().map(display_info).collect();
    if monitors.len() > 1 {
        if let Some(all) = capture::all_monitors_monitor(monitors) {
            displays.push(display_info(&all));
        }
    }
    displays
}

fn resolve_display(monitors: &[Monitor], index: usize) -> Option<Monitor> {
    if index == capture::ALL_MONITORS_INDEX {
        if monitors.len() < 2 {
            return None;
        }
        return capture::all_monitors_monitor(monitors);
    }
    monitors
        .iter()
        .find(|monitor| monitor.index == index)
        .cloned()
}

/// Owns one capture session and its forwarding thread so a viewer can switch
/// displays without reconnecting.
struct CaptureStream {
    session: capture::CaptureSession,
    forward: Option<std::thread::JoinHandle<()>>,
    stop_forward: Arc<AtomicBool>,
}

impl CaptureStream {
    fn start(
        monitor: &Monitor,
        desktop_following: bool,
        live: Arc<capture::LiveSettings>,
        frame_tx: mpsc::Sender<Frame>,
        ctrl_tx: mpsc::UnboundedSender<ServerMsg>,
        error_tx: mpsc::UnboundedSender<String>,
    ) -> Result<Self, String> {
        let forward_live = live.clone();
        let mut session = if desktop_following {
            capture::CaptureSession::start_desktop(monitor, live, Some(ctrl_tx))
        } else {
            capture::CaptureSession::start_with_video(monitor, live, Some(ctrl_tx))
        }?;
        let frames = session
            .take_frames()
            .ok_or_else(|| "Could not open the screen capture stream".to_string())?;
        let error_handle = session.error_handle();
        let stop_forward = Arc::new(AtomicBool::new(false));
        let thread_stop = stop_forward.clone();
        let forward = std::thread::Builder::new()
            .name("rdesk-capture-forward".to_string())
            .spawn(move || loop {
                if thread_stop.load(Ordering::Relaxed) {
                    return;
                }
                match frames.recv_timeout(Duration::from_millis(400)) {
                    Ok(frame) => {
                        if frame.video {
                            // An H.264 reference frame must never be dropped:
                            // every later delta refers to it, so losing one
                            // scrambles the picture until the next IDR. Apply
                            // backpressure to the capture thread instead,
                            // which in turn drops a frame and asks the encoder
                            // for a keyframe.
                            let started = std::time::Instant::now();
                            if frame_tx.blocking_send(frame).is_err() {
                                return;
                            }
                            let waited = started.elapsed();
                            if waited >= Duration::from_millis(2) {
                                forward_live.note_video_queue_stall(waited);
                            }
                        } else {
                            // JPEG frames supersede each other, so dropping a
                            // stale one only costs latency, never integrity.
                            match frame_tx.try_send(frame) {
                                Ok(()) => {}
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    forward_live.note_frame_queue_drop();
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => return,
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if thread_stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let message = error_handle
                            .lock()
                            .ok()
                            .and_then(|slot| slot.clone());
                        if let Some(message) = message {
                            let _ = error_tx.send(message);
                            return;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        if thread_stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let message = error_handle
                            .lock()
                            .ok()
                            .and_then(|slot| slot.clone())
                            .unwrap_or_else(|| {
                                "Screen capture stopped unexpectedly".to_string()
                            });
                        let _ = error_tx.send(message);
                        return;
                    }
                }
            })
            .map_err(|e| format!("Could not start the capture forwarder: {e}"))?;
        Ok(Self {
            session,
            forward: Some(forward),
            stop_forward,
        })
    }

    fn stop(&mut self) {
        self.stop_forward.store(true, Ordering::Relaxed);
        self.session.stop();
        if let Some(forward) = self.forward.take() {
            let _ = forward.join();
        }
    }
}

enum SwitchResult {
    Switched,
    /// The new display failed, but the previous capture is running again.
    Restored(String),
    /// The new display failed and the previous capture could not be restored.
    Lost(String),
}

#[allow(clippy::too_many_arguments)]
fn switch_capture(
    capture_stream: &mut CaptureStream,
    current_monitor: &mut Monitor,
    next_monitor: &Monitor,
    desktop_following: bool,
    video_requested: bool,
    live: &Arc<capture::LiveSettings>,
    frame_tx: &mpsc::Sender<Frame>,
    ctrl_tx: &mpsc::UnboundedSender<ServerMsg>,
    capture_error_tx: &mpsc::UnboundedSender<String>,
    events: &Arc<dyn HostEvents>,
) -> SwitchResult {
    if video_requested && desktop_following {
        // Stop the old decoder before the capture thread changes monitors so
        // stale reference frames cannot cross into the new stream.
        let _ = ctrl_tx.send(ServerMsg::VideoMode {
            enabled: false,
            codec: String::new(),
            width: 0,
            height: 0,
            generation: 0,
        });
    }
    capture_stream.stop();
    let previous = current_monitor.clone();
    match CaptureStream::start(
        next_monitor,
        desktop_following,
        live.clone(),
        frame_tx.clone(),
        ctrl_tx.clone(),
        capture_error_tx.clone(),
    ) {
        Ok(stream) => {
            if let Some(note) = stream.session.startup_note() {
                events.log(format!("host capture fallback: {note}"));
            }
            events.log(format!(
                "host capture switched to {} ({})",
                monitor_label(next_monitor),
                stream.session.backend_name()
            ));
            *capture_stream = stream;
            *current_monitor = next_monitor.clone();
            SwitchResult::Switched
        }
        Err(err) => {
            events.log(format!(
                "could not switch to {}: {err}",
                monitor_label(next_monitor)
            ));
            match CaptureStream::start(
                &previous,
                desktop_following,
                live.clone(),
                frame_tx.clone(),
                ctrl_tx.clone(),
                capture_error_tx.clone(),
            ) {
                Ok(stream) => {
                    *capture_stream = stream;
                    SwitchResult::Restored(err)
                }
                Err(restore_err) => {
                    let message = format!(
                        "Screen capture could not restart: {err}; restoring the previous \
                         display failed: {restore_err}"
                    );
                    events.log(message.clone());
                    SwitchResult::Lost(message)
                }
            }
        }
    }
}

/// Re-enumerates the host's displays and keeps the viewer's list and the
/// session's capture selection in sync. Returns the updated monitor and
/// selection when the viewer should be told about a change, or `Err` when
/// capture could not be restored after the selected display disappeared.
#[allow(clippy::too_many_arguments)]
fn sync_displays(
    fresh: Vec<Monitor>,
    session_monitors: &mut Vec<Monitor>,
    displays: &mut Vec<DisplayInfo>,
    selected_display: &mut usize,
    current_monitor: &mut Monitor,
    capture_stream: &mut CaptureStream,
    desktop_following: bool,
    video_requested: bool,
    live: &Arc<capture::LiveSettings>,
    frame_tx: &mpsc::Sender<Frame>,
    ctrl_tx: &mpsc::UnboundedSender<ServerMsg>,
    capture_error_tx: &mpsc::UnboundedSender<String>,
    events: &Arc<dyn HostEvents>,
) -> Result<Option<(Monitor, usize)>, String> {
    if fresh.is_empty() || fresh == *session_monitors {
        return Ok(None);
    }
    let fresh_displays = session_displays(&fresh);
    let selected_valid = if *selected_display == capture::ALL_MONITORS_INDEX {
        fresh.len() > 1
    } else {
        fresh
            .iter()
            .any(|monitor| monitor.index == *selected_display)
    };
    if selected_valid {
        let Some(resolved) = resolve_display(&fresh, *selected_display) else {
            return Ok(None);
        };
        *session_monitors = fresh;
        *displays = fresh_displays;
        *current_monitor = resolved.clone();
        return Ok(Some((resolved, *selected_display)));
    }

    let Some(fallback) = fresh
        .iter()
        .find(|monitor| monitor.primary)
        .or_else(|| fresh.first())
        .cloned()
    else {
        return Ok(None);
    };
    events.log(format!(
        "selected display {} is no longer available; falling back to {}",
        *selected_display,
        monitor_label(&fallback)
    ));
    match switch_capture(
        capture_stream,
        current_monitor,
        &fallback,
        desktop_following,
        video_requested,
        live,
        frame_tx,
        ctrl_tx,
        capture_error_tx,
        events,
    ) {
        SwitchResult::Switched => {
            *session_monitors = fresh;
            *displays = fresh_displays;
            *selected_display = fallback.index;
            Ok(Some((fallback, *selected_display)))
        }
        SwitchResult::Restored(err) => {
            events.log(format!(
                "could not fall back after display change: {err}; keeping previous capture"
            ));
            Ok(None)
        }
        SwitchResult::Lost(message) => Err(message),
    }
}

enum ViewerInput {
    Message(ClientMsg),
    Closed,
    Failed(String),
}

/// Number of download chunks allowed in flight for a v2 viewer. Each chunk is
/// acknowledged after the viewer writes it to disk; the window bounds memory
/// use for multi-gigabyte transfers.
const FILE_DOWNLOAD_WINDOW: usize = 16;
/// Smaller in-flight window for v3's 1 MiB chunks, keeping buffered transfer
/// memory around the same size as the legacy 256 KiB window.
const FILE_DOWNLOAD_WINDOW_V3: usize = 8;
/// Number of v3 chunks grouped into one protocol message and local write.
const FILE_V3_CHUNKS_PER_BATCH: usize = 2;
/// Most dirty-region crops coalesced into one encrypted protocol record.
const MAX_COALESCED_REGIONS: usize = 12;

/// Per-download controls shared by the session loop and its transfer task.
struct DownloadControl {
    paused: AtomicBool,
    cancelled: AtomicBool,
    notify: Notify,
    permits: Semaphore,
}

struct UploadState {
    file: tokio::fs::File,
    path: String,
}

/// Removes the next frame from a writer batch, merging adjacent dirty-region
/// JPEG frames into one multi-crop frame so multiple screen changes from one
/// tick cross the transport as a single encrypted record.
fn take_coalesced_frame(batch: &mut VecDeque<Frame>) -> Option<Frame> {
    let mut frame = batch.pop_front()?;
    if frame.video
        || !frame.partial
        || frame.screen_width == 0
        || frame.screen_height == 0
    {
        return Some(frame);
    }
    let screen_width = frame.screen_width;
    let screen_height = frame.screen_height;
    let generation = frame.video_generation;
    let mut region_count = frame.regions.len().max(1);
    let mut group = vec![frame];
    while let Some(next) = batch.front() {
        if next.video
            || !next.partial
            || next.screen_width != screen_width
            || next.screen_height != screen_height
            || next.video_generation != generation
        {
            break;
        }
        let add = next.regions.len().max(1);
        if region_count + add > MAX_COALESCED_REGIONS {
            break;
        }
        region_count += add;
        group.push(batch.pop_front().expect("front existed"));
    }
    if group.len() == 1 {
        return group.pop();
    }
    let pts_ms = group[0].pts_ms;
    let mut regions: Vec<FrameRegion> = Vec::with_capacity(region_count);
    for mut part in group {
        if part.regions.is_empty() {
            regions.push(FrameRegion {
                jpeg: std::mem::take(&mut part.jpeg),
                x: part.x,
                y: part.y,
                width: part.width,
                height: part.height,
            });
        } else {
            regions.extend(std::mem::take(&mut part.regions));
        }
    }
    frame = Frame {
        jpeg: Vec::new(),
        regions,
        width: 0,
        height: 0,
        x: 0,
        y: 0,
        screen_width,
        screen_height,
        partial: true,
        video: false,
        keyframe: false,
        pts_ms,
        video_generation: generation,
    };
    Some(frame)
}

/// Sends accumulated download chunks as one protocol message. Returns false
/// when the control channel closed.
fn send_download_batch(
    tx: &mpsc::UnboundedSender<ServerMsg>,
    transfer_id: u64,
    batch: &mut Vec<String>,
) -> bool {
    if batch.is_empty() {
        return true;
    }
    let message = if batch.len() == 1 {
        let data = std::mem::take(&mut batch[0]);
        batch.clear();
        ServerMsg::FileChunk { transfer_id, data }
    } else {
        ServerMsg::FileChunks {
            transfer_id,
            chunks: std::mem::take(batch),
        }
    };
    tx.send(message).is_ok()
}

/// Decodes and writes one or more uploaded chunks in order, removing the
/// partial file if any chunk fails.
async fn write_upload_chunks(
    uploads: &mut HashMap<u64, UploadState>,
    transfer_id: u64,
    chunks: &[String],
) -> Option<String> {
    let mut failure = None;
    if let Some(upload) = uploads.get_mut(&transfer_id) {
        for data in chunks {
            match BASE64.decode(data) {
                Ok(bytes) => {
                    if let Err(err) = upload.file.write_all(&bytes).await {
                        failure = Some(format!("Write failed: {err}"));
                        break;
                    }
                }
                Err(err) => {
                    failure = Some(format!("Invalid upload chunk: {err}"));
                    break;
                }
            }
        }
    }
    if failure.is_some() {
        if let Some(upload) = uploads.remove(&transfer_id) {
            drop(upload.file);
            let _ = tokio::fs::remove_file(&upload.path).await;
        }
    }
    failure
}

struct FileSession {
    uploads: HashMap<u64, UploadState>,
    downloads: Arc<Mutex<HashMap<u64, Arc<DownloadControl>>>>,
}

impl FileSession {
    fn new() -> Self {
        Self {
            uploads: HashMap::new(),
            downloads: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn handle(
        &mut self,
        message: ClientMsg,
        ctrl_tx: mpsc::UnboundedSender<ServerMsg>,
        file_v2: bool,
        file_v3: bool,
    ) {
        match message {
        ClientMsg::FileList { path } => {
            let (path, entries, error) = files::list(&path).await;
            let _ = ctrl_tx.send(ServerMsg::FileList {
                path,
                home: files::home(),
                drives: files::drives(),
                entries,
                error,
            });
        }
        ClientMsg::FileDownload {
            transfer_id,
            path,
        } => {
            let control = Arc::new(DownloadControl {
                paused: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
                notify: Notify::new(),
                permits: Semaphore::new(if file_v3 {
                    FILE_DOWNLOAD_WINDOW_V3
                } else {
                    FILE_DOWNLOAD_WINDOW
                }),
            });
            {
                let mut active = self.downloads
                    .lock()
                    .expect("download map lock poisoned");
                if let Some(previous) = active.insert(transfer_id, control.clone()) {
                    previous.cancelled.store(true, Ordering::Relaxed);
                    previous.notify.notify_waiters();
                }
            }
            let tx = ctrl_tx.clone();
            let downloads_ref = self.downloads.clone();
            tokio::spawn(async move {
                let name = Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                let size = tokio::fs::metadata(&path)
                    .await
                    .map(|meta| meta.len())
                    .unwrap_or(0);
                let _ = tx.send(ServerMsg::FileStart {
                    transfer_id,
                    name,
                    size,
                });
                let mut error = String::new();
                let chunk_size = if file_v3 {
                    files::CHUNK_V3
                } else {
                    files::CHUNK
                };
                let batch_limit = if file_v3 {
                    FILE_V3_CHUNKS_PER_BATCH
                } else {
                    1
                };
                let mut batch: Vec<String> = Vec::with_capacity(batch_limit);
                match tokio::fs::File::open(&path).await {
                    Ok(mut file) => {
                        let mut buffer = vec![0u8; chunk_size];
                        loop {
                            loop {
                                if control.cancelled.load(Ordering::Relaxed) {
                                    break;
                                }
                                if !control.paused.load(Ordering::Relaxed) {
                                    break;
                                }
                                // Send a partially accumulated v3 batch
                                // before sleeping while paused.
                                if !send_download_batch(&tx, transfer_id, &mut batch)
                                {
                                    return;
                                }
                                let notified = control.notify.notified();
                                if !control.paused.load(Ordering::Relaxed) {
                                    break;
                                }
                                tokio::select! {
                                    _ = tx.closed() => return,
                                    _ = notified => {}
                                }
                            }
                            if control.cancelled.load(Ordering::Relaxed) {
                                error = "Transfer cancelled".to_string();
                                break;
                            }
                            let permit = if file_v2 {
                                tokio::select! {
                                    _ = tx.closed() => return,
                                    permit = control.permits.acquire() => match permit {
                                        Ok(permit) => Some(permit),
                                        Err(_) => {
                                            error = "Transfer cancelled".to_string();
                                            break;
                                        }
                                    },
                                }
                            } else {
                                None
                            };
                            if control.cancelled.load(Ordering::Relaxed) {
                                error = "Transfer cancelled".to_string();
                                break;
                            }
                            if control.paused.load(Ordering::Relaxed) {
                                continue;
                            }
                            match file.read(&mut buffer).await {
                                Ok(0) => {
                                    if !send_download_batch(
                                        &tx,
                                        transfer_id,
                                        &mut batch,
                                    ) {
                                        return;
                                    }
                                    break;
                                }
                                Ok(read) => {
                                    batch.push(BASE64.encode(&buffer[..read]));
                                    // A v2 permit stays consumed until the
                                    // viewer acknowledges the written chunk(s).
                                    if let Some(permit) = permit {
                                        permit.forget();
                                    }
                                    if batch.len() >= batch_limit
                                        || read < chunk_size
                                    {
                                        if !send_download_batch(
                                            &tx,
                                            transfer_id,
                                            &mut batch,
                                        ) {
                                            return;
                                        }
                                        if !file_v2 {
                                            tokio::time::sleep(
                                                Duration::from_millis(1),
                                            )
                                            .await;
                                        }
                                    }
                                }
                                Err(err) => {
                                    let _ = send_download_batch(
                                        &tx,
                                        transfer_id,
                                        &mut batch,
                                    );
                                    error = format!("Read failed: {err}");
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) => {
                        error = format!("Could not open {path}: {err}");
                    }
                }
                if control.cancelled.load(Ordering::Relaxed)
                    && error.is_empty()
                {
                    error = "Transfer cancelled".to_string();
                }
                let _ = tx.send(ServerMsg::FileDone {
                    transfer_id,
                    error,
                });
                let mut active = downloads_ref
                    .lock()
                    .expect("download map lock poisoned");
                if active
                    .get(&transfer_id)
                    .is_some_and(|current| Arc::ptr_eq(current, &control))
                {
                    active.remove(&transfer_id);
                }
            });
        }
        ClientMsg::FileTransferPause {
            transfer_id,
            paused,
        } => {
            if let Some(control) = self.downloads
                .lock()
                .expect("download map lock poisoned")
                .get(&transfer_id)
                .cloned()
            {
                control.paused.store(paused, Ordering::Relaxed);
                if !paused {
                    control.notify.notify_waiters();
                }
            }
        }
        ClientMsg::FileAck {
            transfer_id,
            count,
        } => {
            if let Some(control) = self.downloads
                .lock()
                .expect("download map lock poisoned")
                .get(&transfer_id)
                .cloned()
            {
                control
                    .permits
                    .add_permits(count.clamp(1, FILE_DOWNLOAD_WINDOW as u32) as usize);
            }
        }
        ClientMsg::FileTransferCancel { transfer_id } => {
            let control = self.downloads
                .lock()
                .expect("download map lock poisoned")
                .remove(&transfer_id);
            if let Some(control) = control {
                control.cancelled.store(true, Ordering::Relaxed);
                control.notify.notify_waiters();
                control.permits.close();
            }
            if let Some(upload) = self.uploads.remove(&transfer_id) {
                drop(upload.file);
                let _ = tokio::fs::remove_file(&upload.path).await;
            }
        }
        ClientMsg::FileUploadStart {
            transfer_id,
            path,
            size: _,
            overwrite,
        } => {
            self.uploads.remove(&transfer_id);
            let result: Result<(), String> = async {
                if let Some(parent) = Path::new(&path).parent() {
                    if !parent.as_os_str().is_empty() {
                        tokio::fs::create_dir_all(parent).await.map_err(|err| {
                            format!(
                                "Could not create {}: {err}",
                                parent.display()
                            )
                        })?;
                    }
                }
                if tokio::fs::try_exists(&path).await.unwrap_or(false) && !overwrite {
                    return Err(format!("{path} already exists"));
                }
                let file = tokio::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&path)
                    .await
                    .map_err(|err| format!("Could not create {path}: {err}"))?;
                self.uploads.insert(
                    transfer_id,
                    UploadState {
                        file,
                        path: path.clone(),
                    },
                );
                Ok(())
            }
            .await;
            if let Err(error) = result {
                let _ = ctrl_tx.send(ServerMsg::FileDone {
                    transfer_id,
                    error,
                });
            }
        }
        ClientMsg::FileChunk {
            transfer_id,
            data,
        } => {
            if let Some(error) = write_upload_chunks(
                &mut self.uploads,
                transfer_id,
                std::slice::from_ref(&data),
            )
            .await
            {
                let _ = ctrl_tx.send(ServerMsg::FileDone {
                    transfer_id,
                    error,
                });
            }
        }
        ClientMsg::FileChunks {
            transfer_id,
            chunks,
        } => {
            if let Some(error) =
                write_upload_chunks(&mut self.uploads, transfer_id, &chunks).await
            {
                let _ = ctrl_tx.send(ServerMsg::FileDone {
                    transfer_id,
                    error,
                });
            }
        }
        ClientMsg::FileUploadDone { transfer_id } => {
            if let Some(mut upload) = self.uploads.remove(&transfer_id) {
                let error = match upload.file.flush().await {
                    Ok(()) => String::new(),
                    Err(err) => format!("Could not finish the upload: {err}"),
                };
                if !error.is_empty() {
                    drop(upload.file);
                    let _ = tokio::fs::remove_file(&upload.path).await;
                }
                let _ = ctrl_tx.send(ServerMsg::FileDone {
                    transfer_id,
                    error,
                });
            } else {
                let _ = ctrl_tx.send(ServerMsg::FileDone {
                    transfer_id,
                    error: "No upload is in progress".to_string(),
                });
            }
        }
        ClientMsg::FileMkdir { path } => {
            let error = files::mkdir(&path).await.err().unwrap_or_default();
            let _ = ctrl_tx.send(ServerMsg::FileOpDone { error });
        }
        ClientMsg::FileDelete { path } => {
            let error = files::delete(&path).await.err().unwrap_or_default();
            let _ = ctrl_tx.send(ServerMsg::FileOpDone { error });
        }
        ClientMsg::FileRename { from, to } => {
            let error = files::rename(&from, &to).await.err().unwrap_or_default();
            let _ = ctrl_tx.send(ServerMsg::FileOpDone { error });
        }
            _ => {}
        }
    }
}

fn is_file_message(message: &ClientMsg) -> bool {
    matches!(
        message,
        ClientMsg::FileList { .. }
            | ClientMsg::FileDownload { .. }
            | ClientMsg::FileTransferPause { .. }
            | ClientMsg::FileAck { .. }
            | ClientMsg::FileTransferCancel { .. }
            | ClientMsg::FileUploadStart { .. }
            | ClientMsg::FileChunk { .. }
            | ClientMsg::FileChunks { .. }
            | ClientMsg::FileUploadDone { .. }
            | ClientMsg::FileMkdir { .. }
            | ClientMsg::FileDelete { .. }
            | ClientMsg::FileRename { .. }
    )
}

pub async fn session(
    events: Arc<dyn HostEvents>,
    cfg: SessionConfig,
    io: BoxedIo,
    peer: String,
    cancel: CancellationToken,
) -> Result<(), String> {
    let (mut reader, mut writer) = tokio::io::split(io);

    let host_intro = match timeout(Duration::from_secs(5), crypto::write_intro(&mut writer)).await
    {
        Ok(Ok(intro)) => intro,
        Ok(Err(_)) | Err(_) => return Ok(()),
    };

    let mode = match timeout(Duration::from_secs(10), crypto::read_mode(&mut reader)).await {
        Ok(Ok(mode)) => mode,
        Ok(Err(crypto::CryptoError::Io(_))) | Err(_) => return Ok(()),
        Ok(Err(err)) => return Err(format!("Viewer handshake failed: {err}")),
    };
    events.log(format!("host session from {peer}: mode {mode}"));

    let intro = host_intro.intro;
    let host_password = cfg
        .password
        .lock()
        .expect("host password lock poisoned")
        .clone();
    let mut approval_code = None;
    let mut resumed_session_id = None;
    let key = match mode {
        crypto::MODE_PASSWORD => {
            let passwords = accepted_passwords(&cfg);
            let refs: Vec<&str> = passwords.iter().map(String::as_str).collect();
            match timeout(
                Duration::from_secs(12),
                crypto::password_host_finish(&mut reader, &refs, &host_intro.intro),
            )
            .await
            {
                Ok(Ok(key)) => key,
                Ok(Err(crypto::CryptoError::Authentication)) => {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    return Err(format!("A viewer at {peer} failed password authentication"));
                }
                Ok(Err(crypto::CryptoError::Io(_))) | Err(_) => return Ok(()),
                Ok(Err(err)) => return Err(format!("Viewer handshake failed: {err}")),
            }
        }
        crypto::MODE_APPROVAL => {
            let keys = match timeout(
                Duration::from_secs(12),
                crypto::approval_host_finish(&mut reader, &mut writer, host_intro),
            )
            .await
            {
                Ok(Ok(keys)) => keys,
                Ok(Err(crypto::CryptoError::Authentication)) => {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    return Err(format!("A viewer at {peer} failed key confirmation"));
                }
                Ok(Err(crypto::CryptoError::Io(_))) | Err(_) => return Ok(()),
                Ok(Err(err)) => return Err(format!("Viewer handshake failed: {err}")),
            };
            approval_code = Some(keys.code);
            keys.key
        }
        crypto::MODE_RESUME => {
            let resumed = match timeout(
                Duration::from_secs(12),
                crypto::resume_host_finish(
                    &mut reader,
                    &mut writer,
                    &host_intro.intro,
                    &cfg.id,
                    &host_password,
                ),
            )
            .await
            {
                Ok(Ok(resumed)) => resumed,
                Ok(Err(crypto::CryptoError::Authentication)) => {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                    return Err(format!("A viewer at {peer} failed session resume"));
                }
                Ok(Err(crypto::CryptoError::Io(_))) | Err(_) => return Ok(()),
                Ok(Err(err)) => return Err(format!("Viewer resume failed: {err}")),
            };
            events.log(format!("host session resumed from {peer}"));
            resumed_session_id = Some(resumed.session_id);
            resumed.key
        }
        _ => unreachable!("read_mode validates mode"),
    };
    let channel = ChannelCrypto::new(&key);
    let session_id = resumed_session_id.unwrap_or_else(|| util::random_hex(8));
    let resume_token = crypto::issue_resume_token(
        &cfg.id,
        &host_password,
        &session_id,
        util::now_ms(),
        crypto::RESUME_TOKEN_LIFETIME_MS,
    );
    let allow_input = if cfg.view_only {
        Arc::new(AtomicBool::new(false))
    } else {
        cfg.allow_input.clone()
    };
    let forced_view_only = cfg.view_only;
    let emit_status = |update: HostStatusUpdate| {
        if !forced_view_only {
            events.status(update);
        }
    };

    // `read_record` is not cancellation safe. A prompt, stats tick, or
    // cancellation must not interrupt a partially read viewer record, so read
    // in a dedicated task and feed complete messages into the session.
    let (input_tx, mut input_rx) = mpsc::channel::<ViewerInput>(32);
    let reader_crypto = channel.clone();
    let reader_task = tokio::spawn(async move {
        loop {
            match crypto::read_record(&mut reader, &reader_crypto).await {
                Ok((KIND_JSON, data)) => {
                    let message = match serde_json::from_slice::<ClientMsg>(&data) {
                        Ok(message) => ViewerInput::Message(message),
                        Err(err) => {
                            ViewerInput::Failed(format!("Viewer sent an invalid command: {err}"))
                        }
                    };
                    let failed = matches!(&message, ViewerInput::Failed(_));
                    if input_tx.send(message).await.is_err() || failed {
                        break;
                    }
                }
                Ok((KIND_FRAME, _)) | Ok((_, _)) => {}
                Err(crypto::CryptoError::Io(_)) => {
                    let _ = input_tx.send(ViewerInput::Closed).await;
                    break;
                }
                Err(err) => {
                    let _ = input_tx
                        .send(ViewerInput::Failed(format!(
                            "Viewer connection ended: {err}"
                        )))
                        .await;
                    break;
                }
            }
        }
    });

    if let Some(code) = approval_code {
        let (viewer_name, password_ok) = match timeout(
            Duration::from_secs(10),
            input_rx.recv(),
        )
        .await
        {
            Ok(Some(ViewerInput::Message(ClientMsg::RequestAccess {
                name,
                password_proof,
            }))) => {
                let viewer_name = util::sanitize_label(&name, 64);
                let password_ok = password_proof
                    .as_deref()
                    .and_then(|encoded| BASE64.decode(encoded).ok())
                    .map(|proof| verify_any_password(&cfg, &intro, &proof))
                    .unwrap_or(false);
                (viewer_name, password_ok)
            }
            Ok(Some(ViewerInput::Message(_))) => {
                return Err("Viewer sent an unexpected approval request".to_string())
            }
            Ok(Some(ViewerInput::Closed)) | Ok(None) => {
                return Err("Viewer disconnected before requesting access".to_string())
            }
            Ok(Some(ViewerInput::Failed(err))) => return Err(err),
            Err(_) => return Err("Viewer did not request access in time".to_string()),
        };

        let accepted = if password_ok {
            // A correct password authorizes the session immediately.
            events.log(format!("host password accepted for {peer}"));
            true
        } else {
            // No password (or a wrong one): the host decides.
            let request_id = util::random_hex(8);
            let mut decision_rx = events.open_approval(ApprovalRequest {
                request_id: request_id.clone(),
                peer: peer.clone(),
                name: viewer_name.clone(),
                code,
            })?;

            let accepted = tokio::select! {
                biased;
                _ = cancel.cancelled() => false,
                result = &mut decision_rx => matches!(result, Ok(true)),
                result = timeout(Duration::from_secs(60), async {
                    loop {
                        match input_rx.recv().await {
                            Some(ViewerInput::Message(ClientMsg::PasswordProof { proof })) => {
                                if let Ok(proof) = BASE64.decode(proof) {
                                    if verify_any_password(&cfg, &intro, &proof) {
                                        break true;
                                    }
                                }
                            }
                            Some(ViewerInput::Message(_)) => {}
                            Some(ViewerInput::Closed) | None => break false,
                            Some(ViewerInput::Failed(_)) => break false,
                        }
                    }
                }) => result.unwrap_or(false),
            };

            events.close_approval(&request_id);
            accepted
        };

        let decision = ServerMsg::AccessDecision {
            accepted,
            reason: if accepted {
                String::new()
            } else {
                "The target machine declined the connection".to_string()
            },
        };
        let data = serde_json::to_vec(&decision)
            .map_err(|e| format!("Could not encode the access decision: {e}"))?;
        events.log(format!(
            "host access {} for {peer}",
            if accepted { "accepted" } else { "declined" }
        ));
        let _ = timeout(
            Duration::from_secs(5),
            crypto::write_record(&mut writer, &channel, KIND_JSON, &data),
        )
        .await;
        if !accepted {
            return Ok(());
        }
    }

    let hello = ServerMsg::Hello {
        host_id: cfg.id.clone(),
        hostname: cfg.hostname.clone(),
        width: cfg.monitor.width,
        height: cfg.monitor.height,
        monitor: monitor_label(&cfg.monitor),
        session_id: session_id.clone(),
        input_enabled: allow_input.load(Ordering::Relaxed),
        // FitDisplay is accepted for protocol compatibility but ignored: the
        // host display is never resized (mode switching blanked the screen);
        // the viewer scales the stream to fit instead.
        fit_display: false,
        // The desktop-following agent is the only path that can reach the
        // Windows sign-in and UAC secure desktops.
        secure_login: cfg.desktop_following,
        sas: cfg.desktop_following && crate::sas::allowed(),
        clipboard: cfg!(any(windows, target_os = "linux")),
        host_version: crate::APP_VERSION.to_string(),
        resume_token,
        file_transfer_v2: true,
        file_transfer_v3: true,
        shell: shell::shell_name().to_string(),
        tools: true,
    };
    let hello_json =
        serde_json::to_vec(&hello).map_err(|e| format!("Could not encode the host hello: {e}"))?;
    timeout(
        Duration::from_secs(8),
        crypto::write_record(&mut writer, &channel, KIND_JSON, &hello_json),
    )
    .await
    .map_err(|_| "Viewer did not accept the host hello in time".to_string())?
    .map_err(|e| format!("Could not send the host hello: {e}"))?;

    let start = match timeout(Duration::from_secs(12), input_rx.recv()).await {
        Ok(Some(ViewerInput::Message(ClientMsg::RemoteUpdate))) => {
            // A viewer can ask the host service to update without opening a
            // screen session: authentication has already completed, and this
            // request never starts capture or input.
            let (ok, message) = match events.request_update() {
                Ok(()) => (
                    true,
                    "Host update started — the host will restart shortly".to_string(),
                ),
                Err(err) => (false, err),
            };
            events.log(if ok {
                "viewer requested an immediate host update without a session".to_string()
            } else {
                format!("viewer remote update rejected: {message}")
            });
            let reply = serde_json::to_vec(&ServerMsg::UpdateResult { ok, message })
                .map_err(|err| format!("Could not encode the update result: {err}"))?;
            let _ = timeout(
                Duration::from_secs(5),
                crypto::write_record(&mut writer, &channel, KIND_JSON, &reply),
            )
            .await;
            reader_task.abort();
            tokio::time::sleep(Duration::from_millis(80)).await;
            return Ok(());
        }
        Ok(Some(ViewerInput::Message(ClientMsg::RemoteRestart))) => {
            // Same sessionless path as RemoteUpdate, gated on full-control
            // input so a view-only session cannot reboot the host.
            let (ok, message) = if !allow_input.load(Ordering::Relaxed) {
                (
                    false,
                    "Remote restart requires full-control input on the host".to_string(),
                )
            } else {
                match events.request_restart() {
                    Ok(()) => (
                        true,
                        "Machine restart requested — the host will restart shortly".to_string(),
                    ),
                    Err(err) => (false, err),
                }
            };
            events.log(if ok {
                "viewer requested a machine restart without a session".to_string()
            } else {
                format!("viewer machine restart rejected: {message}")
            });
            let reply = serde_json::to_vec(&ServerMsg::RestartResult { ok, message })
                .map_err(|err| format!("Could not encode the restart result: {err}"))?;
            let _ = timeout(
                Duration::from_secs(5),
                crypto::write_record(&mut writer, &channel, KIND_JSON, &reply),
            )
            .await;
            reader_task.abort();
            tokio::time::sleep(Duration::from_millis(80)).await;
            return Ok(());
        }
        Ok(Some(ViewerInput::Message(ClientMsg::RemoteWindowsUpdate))) => {
            let (ok, message) = if !allow_input.load(Ordering::Relaxed) {
                (
                    false,
                    "Windows Update requires full-control input on the host".to_string(),
                )
            } else {
                match events.request_windows_update() {
                    Ok(message) => (true, message),
                    Err(err) => (false, err),
                }
            };
            events.log(if ok {
                "viewer requested Windows Update without a session".to_string()
            } else {
                format!("viewer Windows Update rejected: {message}")
            });
            let reply = serde_json::to_vec(&ServerMsg::WindowsUpdateResult { ok, message })
                .map_err(|err| format!("Could not encode the Windows Update result: {err}"))?;
            let _ = timeout(
                Duration::from_secs(5),
                crypto::write_record(&mut writer, &channel, KIND_JSON, &reply),
            )
            .await;
            reader_task.abort();
            tokio::time::sleep(Duration::from_millis(80)).await;
            return Ok(());
        }
        Ok(Some(ViewerInput::Message(ClientMsg::OpenTools))) => {
            events.log(format!("host tools-only session from {peer}"));
            return run_tool_session(
                events,
                allow_input,
                peer,
                writer,
                channel,
                input_rx,
                reader_task,
                cancel,
            )
            .await;
        }
        Ok(Some(ViewerInput::Message(ClientMsg::Start {
            fps,
            quality,
            max_width,
            name,
            cursor,
            partial,
            video,
            file_v2,
            file_v3,
            view_only,
        }))) => (
            CaptureSettings::clamped(fps, quality, max_width),
            name,
            cursor,
            partial,
            video,
            file_v2,
            file_v3,
            view_only,
        ),
        Ok(Some(ViewerInput::Message(_))) => {
            return Err("Viewer sent an unexpected first message".to_string())
        }
        Ok(Some(ViewerInput::Closed)) | Ok(None) => {
            return Err("Viewer handshake ended early".to_string())
        }
        Ok(Some(ViewerInput::Failed(err))) => return Err(err),
        Err(_) => return Err("Viewer did not request a screen stream in time".to_string()),
    };

    events.log(format!(
        "host stream requested by {peer}: {} fps, quality {}, max width {}, partial {}, file v2 {}, file v3 {}",
        start.0.fps, start.0.quality, start.0.max_width, start.3, start.5, start.6
    ));

    let settings = start.0;
    // The desktop (GDI) backend can leave the pointer out of the bitmap and
    // report its shape instead, which removes the pointer from the frame
    // latency path. The WGC fallback keeps drawing it.
    let overlay_cursor = start.2 && cfg.desktop_following;
    if overlay_cursor {
        events.log("pointer overlay enabled (viewer draws the cursor locally)".to_string());
    } else if start.2 {
        events.log("pointer stays in frames (capture backend has no overlay)".to_string());
    }
    let mut viewer_device = viewer_device_label(&start.1, &peer);
    let mut peer_label = if viewer_device == peer {
        peer.clone()
    } else {
        format!("{viewer_device} · {peer}")
    };
    let mut viewer_view_only = start.7;
    let emit_indicator = |viewer_device: &str, viewer_view_only: bool, allowed: bool| {
        if forced_view_only {
            return;
        }
        if viewer_view_only || !allowed {
            events.indicator(HostIndicatorUpdate::Hidden);
        } else {
            events.indicator(HostIndicatorUpdate::Active {
                device: viewer_device.to_string(),
            });
        }
    };
    let mut session_monitors = match capture::list_monitors_fresh() {
        Ok(monitors) if !monitors.is_empty() => monitors,
        _ => vec![cfg.monitor.clone()],
    };
    let mut displays = session_displays(&session_monitors);
    let mut selected_display = if cfg.monitor.index == capture::ALL_MONITORS_INDEX
        && session_monitors.len() > 1
    {
        capture::ALL_MONITORS_INDEX
    } else if session_monitors
        .iter()
        .any(|monitor| monitor.index == cfg.monitor.index)
    {
        cfg.monitor.index
    } else {
        session_monitors
            .iter()
            .find(|monitor| monitor.primary)
            .or_else(|| session_monitors.first())
            .map(|monitor| monitor.index)
            .unwrap_or(0)
    };
    let mut current_monitor =
        resolve_display(&session_monitors, selected_display).unwrap_or_else(|| cfg.monitor.clone());
    let monitor_text = monitor_label(&current_monitor);

    emit_status(HostStatusUpdate::Connected {
        peer: peer_label.clone(),
        monitor: monitor_text.clone(),
        allow_input: allow_input.load(Ordering::Relaxed),
    });
    emit_indicator(
        &viewer_device,
        viewer_view_only,
        allow_input.load(Ordering::Relaxed),
    );

    let live = Arc::new(capture::LiveSettings::new(settings));
    live.set_draw_cursor(!overlay_cursor || !allow_input.load(Ordering::Relaxed));
    live.set_partial(start.3);
    live.set_video(start.4);
    let (frame_tx, frame_rx) = mpsc::channel::<Frame>(if start.4 { 8 } else { 1 });
    let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel::<ServerMsg>();
    if start.2 {
        let _ = ctrl_tx.send(ServerMsg::CursorMode {
            enabled: overlay_cursor,
        });
    }
    // Tell the viewer once whether this session can carry dirty-region frames.
    // Only viewers that asked for partial frames understand this message; an
    // older viewer would fail to parse it and drop the session.
    if start.3 {
        let _ = ctrl_tx.send(ServerMsg::StreamMode { partial: true });
    } else if start.4 {
        // A newer viewer that asked for H.264 still understands this message.
        let _ = ctrl_tx.send(ServerMsg::StreamMode { partial: false });
    }
    // The portable Windows host has no H.264 capture path. Linux advertises
    // hardware H.264 through its own capture backends when ffmpeg has one.
    if start.4 && !cfg.desktop_following && cfg!(windows) {
        let _ = ctrl_tx.send(ServerMsg::VideoMode {
            enabled: false,
            codec: String::new(),
            width: 0,
            height: 0,
            generation: 0,
        });
    }
    let (capture_error_tx, mut capture_error_rx) = mpsc::unbounded_channel::<String>();
    let frames_sent = Arc::new(AtomicU64::new(0));
    let bytes_sent = Arc::new(AtomicU64::new(0));
    let frame_width = Arc::new(AtomicU32::new(0));
    let frame_height = Arc::new(AtomicU32::new(0));

    let mut capture_stream = match CaptureStream::start(
        &current_monitor,
        cfg.desktop_following,
        live.clone(),
        frame_tx.clone(),
        ctrl_tx.clone(),
        capture_error_tx.clone(),
    ) {
        Ok(stream) => {
            if let Some(note) = stream.session.startup_note() {
                events.log(format!("host capture fallback: {note}"));
            }
            events.log(format!(
                "host capture started ({})",
                stream.session.backend_name()
            ));
            stream
        }
        Err(err) => {
            let message = format!("Could not start screen capture: {err}");
            if let Ok(data) = serde_json::to_vec(&ServerMsg::Error {
                message: message.clone(),
            }) {
                let _ = timeout(
                    Duration::from_secs(2),
                    crypto::write_record(&mut writer, &channel, KIND_JSON, &data),
                )
                .await;
            }
            return Err(message);
        }
    };
    let _ = ctrl_tx.send(ServerMsg::Displays {
        displays: displays.clone(),
        selected: selected_display,
    });

    let writer_crypto = channel.clone();
    let writer_cancel = cancel.clone();
    let writer_frames = frames_sent.clone();
    let writer_bytes = bytes_sent.clone();
    let writer_width = frame_width.clone();
    let writer_height = frame_height.clone();
    let writer_partial = start.3;
    let writer_live = live.clone();
    let writer_task = tokio::spawn(async move {
        let mut ctrl_rx = ctrl_rx;
        let mut frame_rx = frame_rx;
        let mut ctrl_buf = Vec::with_capacity(512);
        // Diagnostic capture: drop a marker file and the next session writes
        // the exact H.264 payloads it sends, with their frame headers.
        let mut dump = if std::path::Path::new(r"C:\ProgramData\rDesk\h264-dump.enable").exists()
        {
            std::fs::File::create(r"C:\ProgramData\rDesk\h264-dump.bin").ok()
        } else {
            None
        };
        let mut dump_bytes = 0usize;
        loop {
            writer_live.observe_queues(frame_rx.len(), ctrl_rx.len());
            tokio::select! {
                biased;
                Some(msg) = ctrl_rx.recv() => {
                    ctrl_buf.clear();
                    if serde_json::to_writer(&mut ctrl_buf, &msg).is_err() {
                        break;
                    }
                    let started = TokioInstant::now();
                    let result = crypto::write_record(
                        &mut writer,
                        &writer_crypto,
                        KIND_JSON,
                        &ctrl_buf,
                    )
                    .await;
                    writer_live.note_output_write(false, started.elapsed());
                    if result.is_err() {
                        break;
                    }
                }
                Some(frame) = frame_rx.recv() => {
                    // Drain frames that arrived while the previous record was
                    // written, then coalesce adjacent dirty-region JPEG frames
                    // into one multi-crop record before encryption.
                    let mut batch: VecDeque<Frame> = VecDeque::new();
                    batch.push_back(frame);
                    while let Ok(next) = frame_rx.try_recv() {
                        batch.push_back(next);
                    }
                    while let Some(frame) = take_coalesced_frame(&mut batch) {
                        let is_video = frame.video;
                        let (kind, payload) = if is_video {
                            (KIND_VIDEO, std::borrow::Cow::Owned(frame.video_payload()))
                        } else {
                            (KIND_FRAME, frame.payload(writer_partial))
                        };
                        if is_video && dump_bytes < 512 * 1024 * 1024 {
                            if let Some(file) = dump.as_mut() {
                                use std::io::Write;
                                let bytes = payload.as_ref();
                                let _ = file.write_all(&(bytes.len() as u32).to_le_bytes());
                                let _ = file.write_all(bytes);
                                dump_bytes += bytes.len() + 4;
                            }
                        }
                        let started = TokioInstant::now();
                        let result = crypto::write_record(
                            &mut writer,
                            &writer_crypto,
                            kind,
                            payload.as_ref(),
                        )
                        .await;
                        writer_live.note_output_write(true, started.elapsed());
                        if result.is_err() {
                            return;
                        }
                        writer_frames.fetch_add(1, Ordering::Relaxed);
                        writer_bytes.fetch_add(payload.len() as u64, Ordering::Relaxed);
                        if !frame.partial {
                            writer_width.store(frame.width, Ordering::Relaxed);
                            writer_height.store(frame.height, Ordering::Relaxed);
                        }
                    }
                }
                else => break,
            }
        }
        writer_cancel.cancel();
    });

    // Windows can inject from any thread, so the portable host applies input
    // directly. Linux uinput devices live in the input worker's thread-local
    // storage, so the worker must own input there even in portable mode.
    let use_input_worker = cfg.desktop_following || cfg!(target_os = "linux");
    let mut input_state = if use_input_worker {
        None
    } else {
        Some(InputState::new(current_monitor.clone()))
    };
    let mut input_worker = if use_input_worker {
        Some(InputWorker::start(current_monitor.clone()))
    } else {
        None
    };
    let mut last_allowed = allow_input.load(Ordering::Relaxed);
    let mut timer = interval_at(
        TokioInstant::now() + Duration::from_secs(1),
        Duration::from_secs(1),
    );
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut cursor_timer = interval_at(
        TokioInstant::now() + Duration::from_millis(50),
        Duration::from_millis(50),
    );
    cursor_timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_cursor_shape = "";
    let mut last_perf_log = TokioInstant::now();
    let mut clipboard_timer = interval_at(
        TokioInstant::now() + Duration::from_millis(700),
        Duration::from_millis(700),
    );
    clipboard_timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_clipboard = crate::clipboard::get();
    let mut file_session = FileSession::new();
    let mut active_shell: Option<ShellSession> = None;
    // Liveness: current viewers ping every two seconds. Once a ping has been
    // seen, silence means the link died silently (a half-open TCP connection
    // would otherwise freeze the image until someone reconnected by hand).
    let mut last_client_seen = TokioInstant::now();
    let mut seen_client_ping = false;
    let mut next_display_refresh = TokioInstant::now() + Duration::from_secs(10);

    let result: Result<(), String> = loop {
        tokio::select! {
            _ = cancel.cancelled() => break Ok(()),
            error = capture_error_rx.recv() => {
                let message = error.unwrap_or_else(|| "Screen capture stopped unexpectedly".to_string());
                let _ = ctrl_tx.send(ServerMsg::Error { message: format!("Screen capture stopped: {message}") });
                break Err(format!("Screen capture stopped: {message}"));
            }
            _ = timer.tick() => {
                if seen_client_ping && last_client_seen.elapsed() >= Duration::from_secs(15) {
                    let message = "The viewer stopped responding".to_string();
                    let _ = ctrl_tx.send(ServerMsg::Error { message: message.clone() });
                    break Err(message);
                }
                if TokioInstant::now() >= next_display_refresh {
                    next_display_refresh = TokioInstant::now() + Duration::from_secs(10);
                    if let Ok(fresh) = capture::list_monitors() {
                        match sync_displays(
                            fresh,
                            &mut session_monitors,
                            &mut displays,
                            &mut selected_display,
                            &mut current_monitor,
                            &mut capture_stream,
                            cfg.desktop_following,
                            start.4,
                            &live,
                            &frame_tx,
                            &ctrl_tx,
                            &capture_error_tx,
                            &events,
                        ) {
                            Ok(Some((monitor, selected))) => {
                                current_monitor = monitor.clone();
                                selected_display = selected;
                                if let Some(worker) = input_worker.as_ref() {
                                    worker.set_monitor(monitor.clone());
                                }
                                if let Some(state) = input_state.as_mut() {
                                    state.set_monitor(monitor.clone());
                                }
                                events.log(format!(
                                    "display configuration changed; now showing {}",
                                    monitor_label(&monitor)
                                ));
                                emit_status(HostStatusUpdate::Connected {
                                    peer: peer_label.clone(),
                                    monitor: monitor_label(&monitor),
                                    allow_input: allow_input.load(Ordering::Relaxed),
                                });
                                let _ = ctrl_tx.send(ServerMsg::Displays {
                                    displays: displays.clone(),
                                    selected: selected_display,
                                });
                            }
                            Ok(None) => {}
                            Err(message) => {
                                let _ = ctrl_tx.send(ServerMsg::Error {
                                    message: message.clone(),
                                });
                                break Err(message);
                            }
                        }
                    }
                }
                let frames = frames_sent.swap(0, Ordering::Relaxed);
                let bytes = bytes_sent.swap(0, Ordering::Relaxed);
                let width = frame_width.load(Ordering::Relaxed);
                let height = frame_height.load(Ordering::Relaxed);
                let allowed = allow_input.load(Ordering::Relaxed);
                if allowed != last_allowed {
                    if !allowed {
                        if let Some(worker) = &input_worker {
                            worker.release_all();
                        } else if let Some(state) = input_state.as_mut() {
                            state.release_all();
                        }
                    }
                    last_allowed = allowed;
                    live.set_draw_cursor(!overlay_cursor || !allowed);
                    let _ = ctrl_tx.send(ServerMsg::InputState { enabled: allowed });
                    emit_indicator(&viewer_device, viewer_view_only, allowed);
                }
                let (capture_ms, encode_ms) = live.timings();
                let secure = input_worker
                    .as_ref()
                    .map(|worker| worker.secure_desktop())
                    .unwrap_or(false);
                let stats = ServerMsg::Stats {
                    fps: frames as f32,
                    kbps: (bytes.saturating_mul(8) / 1000) as f32,
                    width,
                    height,
                    input_enabled: allowed,
                    capture_ms,
                    encode_ms,
                    secure,
                };
                let _ = ctrl_tx.send(stats);
                for note in live.take_notes() {
                    events.log(note);
                }
                if last_perf_log.elapsed() >= Duration::from_secs(15) {
                    last_perf_log = TokioInstant::now();
                    let (capture_ms, encode_ms) = live.timings();
                    let video = live.video_diagnostics();
                    events.log(format!(
                        "capture {capture_ms:.1} ms, encode {encode_ms:.1} ms, {frames} fps, \
                         video {} frames/{} keys/{} idr, max {} B, {} nals, {} slices, \
                         pts back {}, in {}/{}, drops {}, held {}",
                        video.frames,
                        video.keyframes,
                        video.idrs,
                        video.max_bytes,
                        video.max_nals,
                        video.max_slices,
                        video.pts_regressions,
                        video.inputs,
                        video.refused,
                        video.drops,
                        video.discards
                    ));
                    let transport = live.take_transport_diagnostics();
                    let avg_frame_ms = if transport.output_frames > 0 {
                        transport.output_frame_us as f64 / transport.output_frames as f64
                            / 1000.0
                    } else {
                        0.0
                    };
                    let avg_ctrl_ms = if transport.output_ctrl > 0 {
                        transport.output_ctrl_us as f64 / transport.output_ctrl as f64
                            / 1000.0
                    } else {
                        0.0
                    };
                    events.log(format!(
                        "transport: queued frame drops {}, video stalls {} ({} ms), \
                         peak queues frames {}/ctrl {}, writes frames {} avg {:.1} ms, \
                         ctrl {} avg {:.1} ms",
                        transport.frame_drops,
                        transport.video_stalls,
                        transport.video_stall_ms,
                        transport.max_frame_queue,
                        transport.max_ctrl_queue,
                        transport.output_frames,
                        avg_frame_ms,
                        transport.output_ctrl,
                        avg_ctrl_ms
                    ));
                }
                emit_status(HostStatusUpdate::Stats {
                    fps: frames as f32,
                    kbps: (bytes.saturating_mul(8) / 1000) as f32,
                    width,
                    height,
                    allow_input: allowed,
                });
            }
            _ = clipboard_timer.tick() => {
                let allowed = allow_input.load(Ordering::Relaxed);
                let secure = input_worker
                    .as_ref()
                    .map(|worker| worker.secure_desktop())
                    .unwrap_or(false);
                if allowed && !secure {
                    if let Some(text) = crate::clipboard::get() {
                        if last_clipboard.as_deref() != Some(text.as_str()) {
                            last_clipboard = Some(text.clone());
                            if text.len() <= crate::clipboard::MAX_TEXT {
                                let _ = ctrl_tx.send(ServerMsg::Clipboard { text });
                            }
                        }
                    }
                }
            }
            _ = cursor_timer.tick(), if overlay_cursor => {
                let shape = live.cursor_shape();
                if shape != last_cursor_shape {
                    last_cursor_shape = shape;
                    let _ = ctrl_tx.send(ServerMsg::Cursor {
                        shape: shape.to_string(),
                    });
                }
            }
            input = input_rx.recv() => {
                last_client_seen = TokioInstant::now();
                match input {
                    // Ignored: the host display is never resized; viewers scale
                    // the stream locally so there is no mode-switch blanking.
                    Some(ViewerInput::Message(ClientMsg::FitDisplay { .. })) => {}
                    Some(ViewerInput::Message(ClientMsg::SendSas)) => {
                        if allow_input.load(Ordering::Relaxed) {
                            events.log("viewer sent Ctrl+Alt+Del".to_string());
                            let message = match events.send_sas() {
                                Ok(()) => "Ctrl+Alt+Del sent".to_string(),
                                Err(err) => format!("Could not send Ctrl+Alt+Del: {err}"),
                            };
                            events.log(message.clone());
                            let _ = ctrl_tx.send(ServerMsg::Info { message });
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::ShellStart)) => {
                        if !allow_input.load(Ordering::Relaxed) {
                            events.log(
                                "viewer requested remote CLI but host input is disabled"
                                    .to_string(),
                            );
                            let _ = ctrl_tx.send(ServerMsg::ShellExited {
                                message: "Remote CLI requires full-control input on the host"
                                    .to_string(),
                            });
                        } else {
                            if let Some(mut previous) = active_shell.take() {
                                previous.stop();
                            }
                            match ShellSession::spawn(ctrl_tx.clone()) {
                                Ok(session) => {
                                    let name = session.name().to_string();
                                    active_shell = Some(session);
                                    events.log(format!("viewer opened a remote {name} CLI"));
                                    let _ = ctrl_tx.send(ServerMsg::ShellStarted { shell: name });
                                }
                                Err(err) => {
                                    let message = format!("Could not open remote CLI: {err}");
                                    events.log(message.clone());
                                    let _ = ctrl_tx.send(ServerMsg::ShellExited { message });
                                }
                            }
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::ShellInput { data })) => {
                        if allow_input.load(Ordering::Relaxed) && data.len() <= 32 * 1024 {
                            if let Some(mut session) = active_shell.take() {
                                if let Err(err) = session.write(&data).await {
                                    events.log(format!("remote CLI write failed: {err}"));
                                    let _ = ctrl_tx.send(ServerMsg::ShellExited {
                                        message: format!("Remote CLI failed: {err}"),
                                    });
                                } else {
                                    active_shell = Some(session);
                                }
                            }
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::ShellStop)) => {
                        if let Some(mut session) = active_shell.take() {
                            session.stop();
                            events.log("viewer closed the remote CLI".to_string());
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::ShellEof)) => {
                        if let Some(mut session) = active_shell.take() {
                            session.close_stdin();
                            active_shell = Some(session);
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::RequestKeyframe)) => {
                        events.log("viewer requested a keyframe".to_string());
                        live.request_keyframe();
                    }
                    Some(ViewerInput::Message(ClientMsg::ViewerLog { message })) => {
                        events.log(format!("viewer: {message}"));
                    }
                    Some(ViewerInput::Message(ClientMsg::Clipboard { text })) => {
                        let secure = input_worker
                            .as_ref()
                            .map(|worker| worker.secure_desktop())
                            .unwrap_or(false);
                        if allow_input.load(Ordering::Relaxed)
                            && !secure
                            && text.len() <= crate::clipboard::MAX_TEXT
                        {
                            match crate::clipboard::set(&text) {
                                Ok(()) => last_clipboard = Some(text),
                                Err(err) => events.log(format!("viewer clipboard: {err}")),
                            }
                        }
                    }
                    Some(ViewerInput::Message(message)) if is_file_message(&message) => {
                        file_session
                            .handle(message, ctrl_tx.clone(), start.5, start.6)
                            .await;
                    }
                    Some(ViewerInput::Message(ClientMsg::OpenTools)) => {}
                    Some(ViewerInput::Message(ClientMsg::Unknown)) => {}
                    Some(ViewerInput::Message(ClientMsg::SelectDisplay { index })) => {
                        // Refresh first so a monitor added, removed, or
                        // rearranged since the last periodic scan is reflected
                        // before resolving the requested index.
                        if let Ok(fresh) = capture::list_monitors_fresh() {
                            match sync_displays(
                                fresh,
                                &mut session_monitors,
                                &mut displays,
                                &mut selected_display,
                                &mut current_monitor,
                                &mut capture_stream,
                                cfg.desktop_following,
                                start.4,
                                &live,
                                &frame_tx,
                                &ctrl_tx,
                                &capture_error_tx,
                                &events,
                            ) {
                                Ok(Some((monitor, selected))) => {
                                    current_monitor = monitor.clone();
                                    selected_display = selected;
                                    if let Some(worker) = input_worker.as_ref() {
                                        worker.set_monitor(monitor.clone());
                                    }
                                    if let Some(state) = input_state.as_mut() {
                                        state.set_monitor(monitor.clone());
                                    }
                                    emit_status(HostStatusUpdate::Connected {
                                        peer: peer_label.clone(),
                                        monitor: monitor_label(&monitor),
                                        allow_input: allow_input.load(Ordering::Relaxed),
                                    });
                                    let _ = ctrl_tx.send(ServerMsg::Displays {
                                        displays: displays.clone(),
                                        selected: selected_display,
                                    });
                                }
                                Ok(None) => {}
                                Err(message) => {
                                    let _ = ctrl_tx.send(ServerMsg::Error {
                                        message: message.clone(),
                                    });
                                    break Err(message);
                                }
                            }
                        }
                        if index == selected_display {
                            let _ = ctrl_tx.send(ServerMsg::Displays {
                                displays: displays.clone(),
                                selected: selected_display,
                            });
                        } else if let Some(next_monitor) = resolve_display(&session_monitors, index) {
                            events.log(format!(
                                "viewer requested display {}",
                                monitor_label(&next_monitor)
                            ));
                            match switch_capture(
                                &mut capture_stream,
                                &mut current_monitor,
                                &next_monitor,
                                cfg.desktop_following,
                                start.4,
                                &live,
                                &frame_tx,
                                &ctrl_tx,
                                &capture_error_tx,
                                &events,
                            ) {
                                SwitchResult::Switched => {
                                    selected_display = index;
                                    let active = current_monitor.clone();
                                    if let Some(worker) = input_worker.as_ref() {
                                        worker.set_monitor(active.clone());
                                    }
                                    if let Some(state) = input_state.as_mut() {
                                        state.set_monitor(active.clone());
                                    }
                                    emit_status(HostStatusUpdate::Connected {
                                        peer: peer_label.clone(),
                                        monitor: monitor_label(&active),
                                        allow_input: allow_input.load(Ordering::Relaxed),
                                    });
                                    let _ = ctrl_tx.send(ServerMsg::Displays {
                                        displays: displays.clone(),
                                        selected: selected_display,
                                    });
                                }
                                SwitchResult::Restored(err) => {
                                    let _ = ctrl_tx.send(ServerMsg::Info {
                                        message: format!(
                                            "Could not switch display: {err}"
                                        ),
                                    });
                                    let _ = ctrl_tx.send(ServerMsg::Displays {
                                        displays: displays.clone(),
                                        selected: selected_display,
                                    });
                                }
                                SwitchResult::Lost(message) => {
                                    let _ = ctrl_tx.send(ServerMsg::Error {
                                        message: message.clone(),
                                    });
                                    break Err(message);
                                }
                            }
                        } else {
                            let _ = ctrl_tx.send(ServerMsg::Info {
                                message: "That display is not available".to_string(),
                            });
                            let _ = ctrl_tx.send(ServerMsg::Displays {
                                displays: displays.clone(),
                                selected: selected_display,
                            });
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::Start { fps, quality, max_width, name, video, view_only, .. })) => {
                        live.set(CaptureSettings::clamped(fps, quality, max_width));
                        live.set_video(video);
                        live.set_draw_cursor(!overlay_cursor || !last_allowed);
                        if !name.trim().is_empty() {
                            viewer_device = viewer_device_label(&name, &peer);
                            let label = if viewer_device == peer {
                                peer.clone()
                            } else {
                                format!("{viewer_device} · {peer}")
                            };
                            peer_label = label.clone();
                            emit_status(HostStatusUpdate::Peer { label });
                            if !forced_view_only
                                && !viewer_view_only
                                && allow_input.load(Ordering::Relaxed)
                            {
                                events.indicator(HostIndicatorUpdate::Peer {
                                    device: viewer_device.clone(),
                                });
                            }
                        }
                        if !forced_view_only && viewer_view_only != view_only {
                            viewer_view_only = view_only;
                            events.log(format!(
                                "viewer switched to {} mode",
                                if viewer_view_only { "view-only" } else { "full control" }
                            ));
                            emit_indicator(
                                &viewer_device,
                                viewer_view_only,
                                allow_input.load(Ordering::Relaxed),
                            );
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::SetViewOnly { enabled })) => {
                        if !forced_view_only && viewer_view_only != enabled {
                            viewer_view_only = enabled;
                            events.log(format!(
                                "viewer switched to {} mode",
                                if enabled { "view-only" } else { "full control" }
                            ));
                            emit_indicator(
                                &viewer_device,
                                viewer_view_only,
                                allow_input.load(Ordering::Relaxed),
                            );
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::RemoteUpdate)) => {
                        let (ok, message, log) = if !allow_input.load(Ordering::Relaxed) {
                            (
                                false,
                                "Remote update requires full-control input on the host"
                                    .to_string(),
                                "viewer requested remote update but host input is disabled"
                                    .to_string(),
                            )
                        } else {
                            match events.request_update() {
                                Ok(()) => (
                                    true,
                                    "Host update started — the host will restart shortly"
                                        .to_string(),
                                    "viewer requested an immediate host update".to_string(),
                                ),
                                Err(err) => (
                                    false,
                                    err.clone(),
                                    format!("viewer requested an immediate host update: {err}"),
                                ),
                            }
                        };
                        events.log(log);
                        let _ = ctrl_tx.send(ServerMsg::UpdateResult { ok, message });
                    }
                    Some(ViewerInput::Message(ClientMsg::RemoteRestart)) => {
                        let (ok, message, log) = if !allow_input.load(Ordering::Relaxed) {
                            (
                                false,
                                "Remote restart requires full-control input on the host"
                                    .to_string(),
                                "viewer requested machine restart but host input is disabled"
                                    .to_string(),
                            )
                        } else {
                            match events.request_restart() {
                                Ok(()) => (
                                    true,
                                    "Machine restart requested — the host will restart shortly"
                                        .to_string(),
                                    "viewer requested a machine restart".to_string(),
                                ),
                                Err(err) => (
                                    false,
                                    err.clone(),
                                    format!("viewer requested a machine restart: {err}"),
                                ),
                            }
                        };
                        events.log(log);
                        let _ = ctrl_tx.send(ServerMsg::RestartResult { ok, message });
                    }
                    Some(ViewerInput::Message(ClientMsg::RemoteWindowsUpdate)) => {
                        let (ok, message, log) = if !allow_input.load(Ordering::Relaxed) {
                            (
                                false,
                                "Windows Update requires full-control input on the host"
                                    .to_string(),
                                "viewer requested Windows Update but host input is disabled"
                                    .to_string(),
                            )
                        } else {
                            match events.request_windows_update() {
                                Ok(message) => (
                                    true,
                                    message.clone(),
                                    format!("viewer requested Windows Update: {message}"),
                                ),
                                Err(err) => (
                                    false,
                                    err.clone(),
                                    format!("viewer requested Windows Update: {err}"),
                                ),
                            }
                        };
                        events.log(log);
                        let _ = ctrl_tx.send(ServerMsg::WindowsUpdateResult { ok, message });
                    }
                    Some(ViewerInput::Message(ClientMsg::Ping { stamp })) => {
                        seen_client_ping = true;
                        let _ = ctrl_tx.send(ServerMsg::Pong { t: stamp });
                    }
                    Some(ViewerInput::Message(ClientMsg::Bye)) => break Ok(()),
                    Some(ViewerInput::Message(ClientMsg::RequestAccess { .. })) => {}
                    Some(ViewerInput::Message(message @ (ClientMsg::Pointer { .. } | ClientMsg::Button { .. } | ClientMsg::Wheel { .. } | ClientMsg::Key { .. }))) => {
                        if allow_input.load(Ordering::Relaxed) {
                            if let Some(worker) = &input_worker {
                                worker.apply(message);
                            } else if let Some(state) = input_state.as_mut() {
                                if let Err(err) = state.apply(&message) {
                                    eprintln!("input injection warning: {err}");
                                }
                            }
                        }
                    }
                    Some(ViewerInput::Message(message @ (ClientMsg::Login { .. } | ClientMsg::TypeText { .. }))) => {
                        if allow_input.load(Ordering::Relaxed) {
                            // Never log the account or password. The operator can
                            // correlate this line with the viewer's explicit action.
                            let action = match &message {
                                ClientMsg::Login { .. } => "viewer requested remote sign-in",
                                _ => "viewer typed text at the remote desktop",
                            };
                            events.log(action.to_string());
                            if let Some(worker) = &input_worker {
                                worker.apply(message);
                            } else if let Some(state) = input_state.as_mut() {
                                if let Err(err) = state.apply(&message) {
                                    eprintln!("input injection warning: {err}");
                                }
                            }
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::PasswordProof { .. })) => {}
                    Some(ViewerInput::Message(_)) => {}
                    Some(ViewerInput::Closed) | None => break Ok(()),
                    Some(ViewerInput::Failed(message)) => break Err(message),
                }
            }
        }
    };

    if let Some(mut session) = active_shell.take() {
        session.stop();
    }
    reader_task.abort();
    capture_stream.stop();
    if let Some(worker) = input_worker.as_mut() {
        worker.stop();
    }
    if let Some(state) = input_state.as_mut() {
        state.release_all();
    }
    let _ = ctrl_tx.send(ServerMsg::Bye {
        reason: "The remote session ended".to_string(),
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    writer_task.abort();

    result
}



/// Runs an authenticated tools-only connection: remote files and a shell, with
/// no capture stream or input injection. It still reports the connection so
/// the target UI can show the floating host banner; stats remain at zero.
async fn run_tool_session(
    events: Arc<dyn HostEvents>,
    allow_input: Arc<AtomicBool>,
    peer: String,
    mut writer: tokio::io::WriteHalf<BoxedIo>,
    channel: ChannelCrypto,
    mut input_rx: mpsc::Receiver<ViewerInput>,
    reader_task: tokio::task::JoinHandle<()>,
    cancel: CancellationToken,
) -> Result<(), String> {
    let peer_label = peer.clone();
    let mut device_label = peer.clone();
    events.status(HostStatusUpdate::Connected {
        peer: peer.clone(),
        monitor: "Remote tools".to_string(),
        allow_input: allow_input.load(Ordering::Relaxed),
    });
    events.indicator(HostIndicatorUpdate::Active {
        device: device_label.clone(),
    });
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ServerMsg>();
    let writer_cancel = cancel.child_token();
    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = writer_cancel.cancelled() => break,
                Some(msg) = ctrl_rx.recv() => {
                    let mut data = Vec::new();
                    if serde_json::to_writer(&mut data, &msg).is_err() {
                        break;
                    }
                    if crypto::write_record(&mut writer, &channel, KIND_JSON, &data)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                else => break,
            }
        }
    });

    let mut active_shell: Option<ShellSession> = None;
    let mut file_session = FileSession::new();
    let result: Result<(), String> = loop {
        tokio::select! {
            _ = cancel.cancelled() => break Ok(()),
            input = input_rx.recv() => {
                match input {
                    Some(ViewerInput::Message(ClientMsg::ShellStart)) => {
                        if !allow_input.load(Ordering::Relaxed) {
                            events.log(
                                "viewer requested remote CLI but host input is disabled".to_string(),
                            );
                            let _ = ctrl_tx.send(ServerMsg::ShellExited {
                                message: "Remote CLI requires full-control input on the host"
                                    .to_string(),
                            });
                        } else {
                            if let Some(mut previous) = active_shell.take() {
                                previous.stop();
                            }
                            match ShellSession::spawn(ctrl_tx.clone()) {
                                Ok(session) => {
                                    let name = session.name().to_string();
                                    active_shell = Some(session);
                                    events.log(format!("viewer opened a remote {name} CLI"));
                                    let _ = ctrl_tx.send(ServerMsg::ShellStarted { shell: name });
                                }
                                Err(err) => {
                                    let message = format!("Could not open remote CLI: {err}");
                                    events.log(message.clone());
                                    let _ = ctrl_tx.send(ServerMsg::ShellExited { message });
                                }
                            }
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::ShellInput { data })) => {
                        if allow_input.load(Ordering::Relaxed) && data.len() <= 32 * 1024 {
                            if let Some(mut session) = active_shell.take() {
                                if let Err(err) = session.write(&data).await {
                                    events.log(format!("remote CLI write failed: {err}"));
                                    let _ = ctrl_tx.send(ServerMsg::ShellExited {
                                        message: format!("Remote CLI failed: {err}"),
                                    });
                                } else {
                                    active_shell = Some(session);
                                }
                            }
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::ShellStop)) => {
                        if let Some(mut session) = active_shell.take() {
                            session.stop();
                            events.log("viewer closed the remote CLI".to_string());
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::ShellEof)) => {
                        if let Some(mut session) = active_shell.take() {
                            session.close_stdin();
                            active_shell = Some(session);
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::Ping { stamp })) => {
                        let _ = ctrl_tx.send(ServerMsg::Pong { t: stamp });
                    }
                    Some(ViewerInput::Message(message)) if is_file_message(&message) => {
                        file_session.handle(message, ctrl_tx.clone(), true, true).await;
                    }
                    Some(ViewerInput::Message(ClientMsg::Start { name, .. })) => {
                        if !name.trim().is_empty() {
                            device_label = viewer_device_label(&name, &peer_label);
                            events.indicator(HostIndicatorUpdate::Peer {
                                device: device_label.clone(),
                            });
                        }
                    }
                    Some(ViewerInput::Message(ClientMsg::Bye)) => break Ok(()),
                    Some(ViewerInput::Message(ClientMsg::RequestAccess { .. })) => {}
                    Some(ViewerInput::Message(ClientMsg::OpenTools)) => {}
                    Some(ViewerInput::Message(ClientMsg::Unknown)) => {}
                    Some(ViewerInput::Message(_)) => {}
                    Some(ViewerInput::Closed) | None => break Ok(()),
                    Some(ViewerInput::Failed(message)) => break Err(message),
                }
            }
        }
    };

    if let Some(mut session) = active_shell.take() {
        session.stop();
    }
    reader_task.abort();
    let _ = ctrl_tx.send(ServerMsg::Bye {
        reason: "The remote session ended".to_string(),
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    writer_task.abort();
    events.log(format!("tools-only session from {peer_label} ended"));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_frame(x: u32, y: u32) -> Frame {
        Frame {
            jpeg: vec![x as u8, y as u8],
            regions: Vec::new(),
            width: 16,
            height: 16,
            x,
            y,
            screen_width: 1920,
            screen_height: 1080,
            partial: true,
            video: false,
            keyframe: false,
            pts_ms: 0,
            video_generation: 1,
        }
    }

    #[test]
    fn banner_device_uses_viewer_hostname_not_relay_or_placeholder() {
        assert_eq!(viewer_device_label("brian-laptop", "relay"), "brian-laptop");
        assert_eq!(viewer_device_label("brian-laptop", "192.168.1.5"), "brian-laptop");
        assert_eq!(viewer_device_label("rDesk device", "192.168.1.5"), "192.168.1.5");
        assert_eq!(viewer_device_label("rDesk device", "relay"), "Unknown");
    }

    #[test]
    fn coalesces_adjacent_dirty_frames() {
        let mut batch = VecDeque::from([test_frame(1, 2), test_frame(3, 4)]);
        let merged = take_coalesced_frame(&mut batch).expect("merged frame");
        assert!(batch.is_empty());
        assert!(merged.partial);
        assert!(!merged.video);
        assert_eq!(merged.screen_width, 1920);
        assert_eq!(merged.regions.len(), 2);
        assert_eq!((merged.regions[0].x, merged.regions[0].y), (1, 2));
        assert_eq!((merged.regions[1].x, merged.regions[1].y), (3, 4));
    }

    #[test]
    fn keeps_video_and_non_partial_frames_separate() {
        let mut video = test_frame(5, 6);
        video.video = true;
        let mut full = test_frame(7, 8);
        full.partial = false;
        let mut batch = VecDeque::from([test_frame(1, 2), video, test_frame(3, 4), full]);
        let first = take_coalesced_frame(&mut batch).expect("partial");
        assert!(first.regions.is_empty());
        let second = take_coalesced_frame(&mut batch).expect("video");
        assert!(second.video);
        let third = take_coalesced_frame(&mut batch).expect("partial");
        assert!(third.regions.is_empty());
        let fourth = take_coalesced_frame(&mut batch).expect("full");
        assert!(!fourth.partial);
        assert!(take_coalesced_frame(&mut batch).is_none());
    }

    #[test]
    fn caps_coalesced_region_count() {
        let mut many = test_frame(0, 0);
        many.regions = (0..MAX_COALESCED_REGIONS)
            .map(|index| FrameRegion {
                jpeg: vec![index as u8],
                x: index as u32,
                y: 0,
                width: 1,
                height: 1,
            })
            .collect();
        let mut batch = VecDeque::from([many, test_frame(1, 1)]);
        let first = take_coalesced_frame(&mut batch).expect("first");
        assert_eq!(first.regions.len(), MAX_COALESCED_REGIONS);
        assert_eq!(batch.len(), 1, "extra frame stays separate");
    }
}
