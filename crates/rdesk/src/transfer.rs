//! Local file-transfer helpers shared by the egui viewer panels.
//!
//! The host protocol carries base64-encoded chunks over the encrypted channel.
//! Downloads are written straight to a locally chosen destination as chunks
//! arrive; uploads read a local file on a background thread and feed chunks
//! through the viewer's flow-controlled upload command channel.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;

use rdesk_core::files::{CHUNK, CHUNK_V3};
use rdesk_core::protocol::ClientMsg;
use rdesk_core::util;

use crate::viewer::UploadHandle;

/// Number of v3 chunks grouped into one protocol message.
const BATCH_V3: usize = 2;
/// Upper bound on uploaded files collected from one drop.
const MAX_DROP_FILES: usize = 2000;
const MAX_DROP_DEPTH: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolMode {
    Cli,
    Files,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TransferDirection {
    Up,
    Down,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TransferState {
    Active,
    Paused,
    Done,
    Error,
    Cancelled,
}

impl TransferState {
    pub fn class_name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Done => "done",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }
}

struct UploadGate {
    paused: bool,
    cancelled: bool,
}

pub struct UploadControl {
    gate: Mutex<UploadGate>,
    wake: Condvar,
    pub done: AtomicU64,
    error: Mutex<Option<String>>,
    pub finished: AtomicBool,
}

impl UploadControl {
    pub fn new() -> Self {
        Self {
            gate: Mutex::new(UploadGate {
                paused: false,
                cancelled: false,
            }),
            wake: Condvar::new(),
            done: AtomicU64::new(0),
            error: Mutex::new(None),
            finished: AtomicBool::new(false),
        }
    }

    pub fn set_paused(&self, paused: bool) {
        let mut gate = self.gate.lock().unwrap_or_else(|err| err.into_inner());
        gate.paused = paused;
        if !paused {
            self.wake.notify_all();
        }
    }

    pub fn cancel(&self) {
        let mut gate = self.gate.lock().unwrap_or_else(|err| err.into_inner());
        gate.cancelled = true;
        gate.paused = false;
        self.wake.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.gate
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .cancelled
    }

    fn wait_until_allowed(&self) -> bool {
        let mut gate = self.gate.lock().unwrap_or_else(|err| err.into_inner());
        loop {
            if gate.cancelled {
                return false;
            }
            if !gate.paused {
                return true;
            }
            gate = self.wake.wait(gate).unwrap_or_else(|err| err.into_inner());
        }
    }

    pub fn fail(&self, message: String) {
        let mut slot = self.error.lock().unwrap_or_else(|err| err.into_inner());
        if slot.is_none() {
            *slot = Some(message);
        }
        self.cancel();
    }

    pub fn error(&self) -> Option<String> {
        self.error
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }
}

impl Default for UploadControl {
    fn default() -> Self {
        Self::new()
    }
}

pub struct FileTransfer {
    pub id: u64,
    pub name: String,
    pub direction: TransferDirection,
    pub total: u64,
    pub done: u64,
    pub state: TransferState,
    pub error: Option<String>,
    pub save_path: Option<String>,
    pub speed: f64,
    pub pausable: bool,
    pub upload: Option<Arc<UploadControl>>,
    writer: Option<BufWriter<File>>,
    last_sample_at: Instant,
    last_sample_bytes: u64,
}

impl FileTransfer {
    pub fn download(id: u64, name: String, total: u64, path: String, pausable: bool) -> Self {
        Self {
            id,
            name,
            direction: TransferDirection::Down,
            total,
            done: 0,
            state: TransferState::Active,
            error: None,
            save_path: Some(path),
            speed: 0.0,
            pausable,
            upload: None,
            writer: None,
            last_sample_at: Instant::now(),
            last_sample_bytes: 0,
        }
    }

    pub fn upload(id: u64, name: String, total: u64, control: Arc<UploadControl>) -> Self {
        Self {
            id,
            name,
            direction: TransferDirection::Up,
            total,
            done: 0,
            state: TransferState::Active,
            error: None,
            save_path: None,
            speed: 0.0,
            pausable: true,
            upload: Some(control),
            writer: None,
            last_sample_at: Instant::now(),
            last_sample_bytes: 0,
        }
    }

    pub fn begin_download(&mut self) -> Result<(), String> {
        if self.writer.is_some() {
            return Ok(());
        }
        let Some(path) = self.save_path.clone() else {
            return Err("No destination selected for the download".to_string());
        };
        if let Some(parent) = Path::new(&path).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("Could not create {}: {err}", parent.display()))?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .map_err(|err| format!("Could not create {path}: {err}"))?;
        self.writer = Some(BufWriter::with_capacity(256 * 1024, file));
        Ok(())
    }

    pub fn write_download_chunks(&mut self, chunks: &[String]) -> Result<usize, String> {
        let path = self.display_path();
        let Some(writer) = self.writer.as_mut() else {
            return Err("The download file is not open".to_string());
        };
        let mut written = 0usize;
        for data in chunks {
            let bytes = BASE64
                .decode(data.as_bytes())
                .map_err(|err| format!("Invalid download chunk: {err}"))?;
            writer
                .write_all(&bytes)
                .map_err(|err| format!("Could not write {path}: {err}"))?;
            written += bytes.len();
        }
        Ok(written)
    }

    pub fn finish_download(&mut self) -> Result<(), String> {
        let Some(mut writer) = self.writer.take() else {
            return Ok(());
        };
        if let Err(err) = writer.flush() {
            let path = self.display_path();
            drop(writer);
            let _ = fs::remove_file(&path);
            return Err(format!("Could not finish {path}: {err}"));
        }
        Ok(())
    }

    pub fn abort_download(&mut self, remove_file: bool) {
        self.writer.take();
        if remove_file {
            if let Some(path) = self.save_path.as_ref() {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn display_path(&self) -> String {
        self.save_path.clone().unwrap_or_else(|| self.name.clone())
    }

    pub fn sample_progress(&mut self) -> u64 {
        if let Some(control) = self.upload.as_ref() {
            if self.state == TransferState::Active || self.state == TransferState::Paused {
                let done = control.done.load(Ordering::Relaxed);
                if done >= self.done {
                    self.done = done;
                }
            }
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_sample_at).as_secs_f64();
        if elapsed >= 0.2 {
            let delta = self.done.saturating_sub(self.last_sample_bytes) as f64;
            let instant = delta / elapsed;
            self.speed = if self.state == TransferState::Active {
                if self.speed > 0.0 {
                    self.speed * 0.6 + instant * 0.4
                } else {
                    instant
                }
            } else {
                0.0
            };
            self.last_sample_at = now;
            self.last_sample_bytes = self.done;
        }
        self.done
    }
}

#[derive(Debug, Clone)]
pub struct PendingUpload {
    pub local_path: PathBuf,
    /// Path components below the current remote directory.
    pub parts: Vec<String>,
}

/// Kicks off one upload thread. The host's `FileDone` message finalizes the
/// transfer list entry; the thread only reports read failures via the control.
pub fn spawn_upload(
    local_path: PathBuf,
    remote_path: String,
    transfer_id: u64,
    size: u64,
    control: Arc<UploadControl>,
    uploads: UploadHandle,
    v3: bool,
) {
    let _ = std::thread::Builder::new()
        .name(format!("rdesk-upload-{transfer_id}"))
        .spawn(move || {
            let result: Result<(), String> = (|| {
                uploads.send_upload(ClientMsg::FileUploadStart {
                    transfer_id,
                    path: remote_path.clone(),
                    size,
                    overwrite: true,
                });
                let mut file = File::open(&local_path)
                    .map_err(|err| format!("Could not open {}: {err}", local_path.display()))?;
                let chunk_size = if v3 { CHUNK_V3 } else { CHUNK };
                let batch_limit = if v3 { BATCH_V3 } else { 1 };
                let mut offset = 0u64;
                let mut buffer = vec![0u8; chunk_size];
                loop {
                    if !control.wait_until_allowed() {
                        return Ok(());
                    }
                    if offset >= size {
                        break;
                    }
                    let mut chunks: Vec<String> = Vec::with_capacity(batch_limit);
                    while chunks.len() < batch_limit && offset < size {
                        if !control.wait_until_allowed() {
                            return Ok(());
                        }
                        let read = file.read(&mut buffer).map_err(|err| {
                            format!("Could not read {}: {err}", local_path.display())
                        })?;
                        if read == 0 {
                            break;
                        }
                        chunks.push(BASE64.encode(&buffer[..read]));
                        offset += read as u64;
                        control.done.store(offset, Ordering::Relaxed);
                        if read < chunk_size {
                            break;
                        }
                    }
                    if chunks.is_empty() {
                        break;
                    }
                    let sent = if chunks.len() == 1 {
                        uploads.send_upload(ClientMsg::FileChunk {
                            transfer_id,
                            data: chunks.pop().expect("one chunk"),
                        })
                    } else {
                        uploads.send_upload(ClientMsg::FileChunks {
                            transfer_id,
                            chunks,
                        })
                    };
                    if !sent {
                        return Ok(());
                    }
                }
                uploads.send_upload(ClientMsg::FileUploadDone { transfer_id });
                Ok(())
            })();
            if let Err(err) = result {
                if !control.is_cancelled() {
                    control.fail(err);
                    uploads.send(ClientMsg::FileTransferCancel { transfer_id });
                }
            }
            control.finished.store(true, Ordering::Relaxed);
        });
}

/// Walks dropped local paths (files or folders) into upload items. Invalid or
/// unreadable entries are reported in the returned error list.
pub fn collect_upload_items(paths: &[PathBuf]) -> (Vec<PendingUpload>, Vec<String>) {
    let mut items = Vec::new();
    let mut errors = Vec::new();
    fn walk(
        local_path: &Path,
        prefix: &[String],
        depth: usize,
        items: &mut Vec<PendingUpload>,
        errors: &mut Vec<String>,
    ) {
        if items.len() >= MAX_DROP_FILES {
            return;
        }
        let meta = match fs::metadata(local_path) {
            Ok(meta) => meta,
            Err(err) => {
                errors.push(format!("Could not inspect {}: {err}", local_path.display()));
                return;
            }
        };
        let name = local_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| local_path.to_string_lossy().to_string());
        let mut parts = prefix.to_vec();
        parts.push(name);
        if meta.is_dir() {
            if depth >= MAX_DROP_DEPTH {
                return;
            }
            match fs::read_dir(local_path) {
                Ok(reader) => {
                    for entry in reader.flatten() {
                        if items.len() >= MAX_DROP_FILES {
                            break;
                        }
                        walk(&entry.path(), &parts, depth + 1, items, errors);
                    }
                }
                Err(err) => {
                    errors.push(format!("Could not open {}: {err}", local_path.display()));
                }
            }
        } else {
            items.push(PendingUpload {
                local_path: local_path.to_path_buf(),
                parts,
            });
        }
    }
    for path in paths {
        walk(path, &[], 0, &mut items, &mut errors);
    }
    (items, errors)
}

pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        return name.to_string();
    }
    let separator = if dir.contains('/') && !dir.contains('\\') {
        "/"
    } else {
        "\\"
    };
    format!("{}{separator}{name}", dir.trim_end_matches(['/', '\\']))
}

pub fn join_remote_parts(dir: &str, parts: &[String]) -> String {
    parts
        .iter()
        .fold(dir.to_string(), |path, part| join_remote(&path, part))
}

pub fn parent_path(path: &str) -> String {
    if path.trim() == "/" {
        return "/".to_string();
    }
    let trimmed = path.trim_end_matches(['/', '\\']);
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{trimmed}\\");
    }
    match trimmed.rfind(['/', '\\']) {
        Some(index) => {
            let parent = &trimmed[..index];
            if parent.len() == 2 && parent.ends_with(':') {
                format!("{parent}\\")
            } else if parent.is_empty() && trimmed.starts_with('/') {
                "/".to_string()
            } else if parent.is_empty() {
                trimmed.to_string()
            } else {
                parent.to_string()
            }
        }
        None => trimmed.to_string(),
    }
}

pub fn place_label(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path.trim().to_string();
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|label| !label.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

pub fn same_path(a: &str, b: &str) -> bool {
    let normalize = |value: &str| value.trim().trim_end_matches(['/', '\\']).to_lowercase();
    normalize(a) == normalize(b)
}

pub fn normalize_mac(input: &str) -> Option<String> {
    let cleaned: String = input
        .trim()
        .chars()
        .filter(|character| !matches!(character, ':' | '-' | '.' | ' ' | '\t'))
        .collect();
    if cleaned.len() != 12
        || !cleaned
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return None;
    }
    let mut bytes = [0u8; 6];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&cleaned[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(rdesk_core::wol::format_mac(bytes))
}

pub fn format_file_size(size: u64) -> String {
    if size < 1024 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else if size < 1024 * 1024 * 1024 {
        format!("{:.1} MB", size as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", size as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

pub fn format_file_date(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let total_seconds = ms / 1000;
    let days = (total_seconds / 86_400) as i64;
    let seconds_of_day = total_seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

pub fn format_transfer_speed(bytes_per_second: f64) -> String {
    if !bytes_per_second.is_finite() || bytes_per_second <= 0.0 {
        return String::new();
    }
    format!("{}/s", format_file_size(bytes_per_second.round() as u64))
}

pub fn format_transfer_eta(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return String::new();
    }
    if seconds < 1.0 {
        "<1s left".to_string()
    } else if seconds < 60.0 {
        format!("{}s left", seconds.round() as u64)
    } else if seconds < 3600.0 {
        format!(
            "{}m {}s left",
            (seconds / 60.0).floor() as u64,
            (seconds % 60.0).round() as u64
        )
    } else {
        format!(
            "{}h {}m left",
            (seconds / 3600.0).floor() as u64,
            ((seconds % 3600.0) / 60.0).round() as u64
        )
    }
}

/// Small helper used by tests to keep the helper list honest.
pub fn timestamp_now() -> u64 {
    util::now_ms()
}
