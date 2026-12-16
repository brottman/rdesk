//! Hardware H.264 encoding on Linux through FFmpeg hardware encoders.
//!
//! FFmpeg is used as an encoder pipe because it already integrates the common
//! Linux hardware H.264 backends (NVENC, VAAPI, Quick Sync, V4L2 M2M). The
//! capture thread writes packed BGRA frames to stdin and a reader thread turns
//! Annex B output into access units for the WebCodecs viewer.

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::OnceLock;
use std::thread::JoinHandle;
use std::time::Duration;

/// Encoder tuning. Dimensions must be even.
#[derive(Debug, Clone, Copy)]
pub struct H264Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
}

impl H264Config {
    pub fn for_preset(width: u32, height: u32, fps: u32, quality: u8) -> Self {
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
    pub data: Vec<u8>,
    pub keyframe: bool,
    pub clean: bool,
    pub idr: bool,
    pub nals: u16,
    pub slices: u16,
    pub pts_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EncoderKind {
    Nvenc,
    Vaapi,
    Qsv,
    V4l2,
}

impl EncoderKind {
    fn name(self) -> &'static str {
        match self {
            Self::Nvenc => "h264_nvenc",
            Self::Vaapi => "h264_vaapi",
            Self::Qsv => "h264_qsv",
            Self::V4l2 => "h264_v4l2m2m",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Nvenc => "FFmpeg NVENC",
            Self::Vaapi => "FFmpeg VAAPI",
            Self::Qsv => "FFmpeg Quick Sync",
            Self::V4l2 => "FFmpeg V4L2 M2M",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "h264_nvenc" | "nvenc" => Some(Self::Nvenc),
            "h264_vaapi" | "vaapi" => Some(Self::Vaapi),
            "h264_qsv" | "qsv" => Some(Self::Qsv),
            "h264_v4l2m2m" | "v4l2" | "v4l2m2m" => Some(Self::V4l2),
            _ => None,
        }
    }
}

fn listed_encoders() -> Option<String> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

fn encoder_has(list: &str, name: &str) -> bool {
    list.lines().any(|line| {
        let mut words = line.split_whitespace();
        let _flags = words.next();
        words.next().is_some_and(|candidate| candidate == name)
    })
}

fn select_encoder() -> Result<EncoderKind, String> {
    static SELECTED: OnceLock<Result<EncoderKind, String>> = OnceLock::new();
    SELECTED
        .get_or_init(|| {
            if let Ok(override_name) = std::env::var("RDESK_LINUX_H264_ENCODER") {
                let name = override_name.trim();
                if !name.is_empty() {
                    let kind = EncoderKind::parse(name)
                        .ok_or_else(|| format!("unsupported RDESK_LINUX_H264_ENCODER={name}"))?;
                    if kind == EncoderKind::Vaapi
                        && !std::path::Path::new("/dev/dri/renderD128").exists()
                    {
                        return Err("VAAPI device /dev/dri/renderD128 is unavailable".to_string());
                    }
                    return Ok(kind);
                }
            }
            let list = listed_encoders().ok_or_else(|| {
                "ffmpeg is not installed; Linux hardware H.264 requires ffmpeg".to_string()
            })?;
            for kind in [
                EncoderKind::Nvenc,
                EncoderKind::Vaapi,
                EncoderKind::Qsv,
                EncoderKind::V4l2,
            ] {
                if !encoder_has(&list, kind.name()) {
                    continue;
                }
                if kind == EncoderKind::Vaapi
                    && !std::path::Path::new("/dev/dri/renderD128").exists()
                {
                    continue;
                }
                return Ok(kind);
            }
            Err("ffmpeg has no supported hardware H.264 encoder (NVENC/VAAPI/QSV/V4L2 M2M)"
                .to_string())
        })
        .clone()
}

/// A short name for the selected hardware encoder, if one is available.
pub fn hardware_encoder_label() -> Option<&'static str> {
    select_encoder().ok().map(EncoderKind::label)
}

fn spawn_encoder(
    kind: EncoderKind,
    config: H264Config,
) -> Result<(Child, ChildStdin, Receiver<Vec<u8>>, JoinHandle<()>), String> {
    let gop = (config.fps * 2).max(30).to_string();
    let bitrate = config.bitrate.to_string();
    let video_size = format!("{}x{}", config.width, config.height);
    let framerate = config.fps.to_string();
    let mut command = Command::new("ffmpeg");
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "bgra",
        "-video_size",
        &video_size,
        "-framerate",
        &framerate,
        "-i",
        "pipe:0",
        "-an",
    ]);
    match kind {
        EncoderKind::Nvenc => {
            command.args([
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p1",
                "-tune",
                "ll",
                "-zerolatency",
                "1",
                "-rc",
                "cbr",
                "-b:v",
                &bitrate,
                "-maxrate",
                &bitrate,
                "-bufsize",
                &bitrate,
                "-g",
                &gop,
                "-bf",
                "0",
                "-pix_fmt",
                "yuv420p",
            ]);
        }
        EncoderKind::Vaapi => {
            command.args([
                "-vaapi_device",
                "/dev/dri/renderD128",
                "-vf",
                "format=nv12,hwupload",
                "-c:v",
                "h264_vaapi",
                "-b:v",
                &bitrate,
                "-maxrate",
                &bitrate,
                "-g",
                &gop,
                "-bf",
                "0",
            ]);
        }
        EncoderKind::Qsv => {
            command.args([
                "-vf",
                "format=nv12",
                "-c:v",
                "h264_qsv",
                "-preset",
                "veryfast",
                "-b:v",
                &bitrate,
                "-maxrate",
                &bitrate,
                "-g",
                &gop,
                "-bf",
                "0",
            ]);
        }
        EncoderKind::V4l2 => {
            command.args([
                "-vf",
                "format=nv12",
                "-c:v",
                "h264_v4l2m2m",
                "-b:v",
                &bitrate,
                "-g",
                &gop,
                "-bf",
                "0",
            ]);
        }
    }
    command
        .args(["-flush_packets", "1", "-f", "h264", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|err| format!("could not start ffmpeg {}: {err}", kind.name()))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "ffmpeg encoder has no input pipe".to_string())?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ffmpeg encoder has no output pipe".to_string())?;
    let (tx, rx): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) = sync_channel(16);
    let reader = std::thread::Builder::new()
        .name("rdesk-h264-stdout".to_string())
        .spawn(move || {
            let mut buffer = [0u8; 64 * 1024];
            loop {
                match stdout.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if tx.send(buffer[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(|err| format!("could not start the ffmpeg output reader: {err}"))?;
    Ok((child, stdin, rx, reader))
}

/// One Annex B stream splitter that emits frames as soon as the next access
/// unit starts. Slice headers are inspected only for `first_mb_in_slice == 0`.
struct AnnexBParser {
    buffer: Vec<u8>,
    current: Vec<u8>,
    has_vcl: bool,
    keyframe: bool,
    idr: bool,
    nals: u16,
    slices: u16,
    next_pts_ms: u64,
    frame_ms: u64,
}

impl AnnexBParser {
    fn new(fps: u32, next_pts_ms: u64) -> Self {
        Self {
            buffer: Vec::new(),
            current: Vec::new(),
            has_vcl: false,
            keyframe: false,
            idr: false,
            nals: 0,
            slices: 0,
            next_pts_ms,
            frame_ms: (1000 / u64::from(fps.max(1))).max(1),
        }
    }

    fn feed(&mut self, bytes: &[u8], out: &mut Vec<EncodedFrame>) {
        self.buffer.extend_from_slice(bytes);
        // Drop bytes before the first start code.
        if let Some(first) = find_start_code(&self.buffer, 0) {
            if first > 0 {
                self.buffer.drain(..first);
            }
        } else {
            // Keep at most a few trailing bytes in case a start code straddles.
            if self.buffer.len() > 4 {
                let keep = self.buffer.len() - 4;
                self.buffer.drain(..keep);
            }
            return;
        }
        loop {
            let Some(pos) = find_start_code(&self.buffer, 0) else {
                break;
            };
            if pos > 0 {
                self.buffer.drain(..pos);
                continue;
            }
            let first_len = start_code_len(&self.buffer).unwrap_or(3);
            let Some(next) = find_start_code(&self.buffer, first_len) else {
                break;
            };
            // Keep a zero byte that is part of a 4-byte start code with the
            // following NAL unit rather than as padding on this one.
            let split = if next > 0 && self.buffer[next - 1] == 0 {
                next - 1
            } else {
                next
            };
            if split <= first_len {
                break;
            }
            let nal = self.buffer[..split].to_vec();
            self.buffer.drain(..split);
            self.process_nal(&nal, out);
        }
    }

    #[cfg(test)]
    fn finish(&mut self, out: &mut Vec<EncodedFrame>) {
        if !self.buffer.is_empty() {
            let nal = std::mem::take(&mut self.buffer);
            if start_code_len(&nal).is_some() {
                self.process_nal(&nal, out);
            }
        }
        self.flush(out);
    }

    fn process_nal(&mut self, nal: &[u8], out: &mut Vec<EncodedFrame>) {
        let Some(sc_len) = start_code_len(nal) else {
            return;
        };
        let Some(&header) = nal.get(sc_len) else {
            return;
        };
        let nal_type = header & 0x1f;
        let vcl = (1..=5).contains(&nal_type);
        let first_mb_zero = vcl
            && nal
                .get(sc_len + 1)
                .map(|byte| (byte & 0x80) != 0)
                .unwrap_or(false);
        let boundary = !self.current.is_empty()
            && ((vcl && self.has_vcl && first_mb_zero)
                || (!vcl && matches!(nal_type, 6 | 7 | 8 | 9) && self.has_vcl));
        if boundary {
            self.flush(out);
        }
        self.current.extend_from_slice(nal);
        self.nals = self.nals.saturating_add(1);
        if vcl {
            self.has_vcl = true;
            self.slices = self.slices.saturating_add(1);
            if nal_type == 5 {
                self.keyframe = true;
                self.idr = true;
            }
        }
    }

    fn flush(&mut self, out: &mut Vec<EncodedFrame>) {
        if self.current.is_empty() {
            return;
        }
        let keyframe = self.keyframe;
        out.push(EncodedFrame {
            data: std::mem::take(&mut self.current),
            keyframe,
            clean: keyframe,
            idr: self.idr,
            nals: self.nals,
            slices: self.slices,
            pts_ms: self.next_pts_ms,
        });
        self.next_pts_ms = self.next_pts_ms.saturating_add(self.frame_ms);
        self.has_vcl = false;
        self.keyframe = false;
        self.idr = false;
        self.nals = 0;
        self.slices = 0;
    }
}

fn start_code_len(bytes: &[u8]) -> Option<usize> {
    if bytes.len() >= 4 && bytes[..4] == [0, 0, 0, 1] {
        Some(4)
    } else if bytes.len() >= 3 && bytes[..3] == [0, 0, 1] {
        Some(3)
    } else {
        None
    }
}

fn find_start_code(bytes: &[u8], from: usize) -> Option<usize> {
    if bytes.len() < 3 || from + 3 > bytes.len() {
        return None;
    }
    let mut index = from;
    while index + 3 <= bytes.len() {
        if bytes[index] == 0 && bytes[index + 1] == 0 && bytes[index + 2] == 1 {
            if index > 0 && bytes[index - 1] == 0 && index > from {
                return Some(index - 1);
            }
            return Some(index);
        }
        index += 1;
    }
    None
}

pub struct LinuxH264Encoder {
    kind: EncoderKind,
    config: H264Config,
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Vec<u8>>,
    reader: Option<JoinHandle<()>>,
    parser: AnnexBParser,
    frames: Vec<EncodedFrame>,
}

impl LinuxH264Encoder {
    pub fn new(config: H264Config) -> Result<Self, String> {
        let kind = select_encoder()?;
        let (child, stdin, rx, reader) = spawn_encoder(kind, config)?;
        Ok(Self {
            kind,
            config,
            child,
            stdin,
            rx,
            reader: Some(reader),
            parser: AnnexBParser::new(config.fps, 0),
            frames: Vec::new(),
        })
    }

    pub fn backend_name(&self) -> &'static str {
        self.kind.label()
    }

    pub fn pts_regressions(&self) -> u64 {
        0
    }

    pub fn input_stats(&self) -> (u64, u64) {
        (0, 0)
    }

    /// Restarts the encoder pipe so the next output begins with a new IDR.
    pub fn restart(&mut self) -> Result<(), String> {
        let next_pts = self.parser.next_pts_ms;
        self.stop_child();
        let (child, stdin, rx, reader) = spawn_encoder(self.kind, self.config)?;
        self.child = child;
        self.stdin = stdin;
        self.rx = rx;
        self.reader = Some(reader);
        self.parser = AnnexBParser::new(self.config.fps, next_pts);
        self.frames.clear();
        Ok(())
    }

    fn stop_child(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    /// Writes one packed BGRA frame and returns any access units completed by
    /// this write. H.264 access units are emitted when the next one starts, so
    /// output trails input by at most one frame.
    pub fn encode(
        &mut self,
        pixels: &[u8],
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>, String> {
        if force_keyframe {
            self.restart()?;
        }
        let expected = self.config.width as usize * self.config.height as usize * 4;
        if pixels.len() < expected {
            return Err(format!(
                "H.264 input is {} bytes, expected at least {expected}",
                pixels.len()
            ));
        }
        self.stdin
            .write_all(&pixels[..expected])
            .map_err(|err| format!("ffmpeg encoder input failed: {err}"))?;
        self.stdin
            .flush()
            .map_err(|err| format!("ffmpeg encoder flush failed: {err}"))?;

        self.drain_output(Duration::from_millis(12))?;
        if let Ok(Some(status)) = self.child.try_wait() {
            return Err(format!(
                "ffmpeg {} exited early ({status})",
                self.kind.name()
            ));
        }
        Ok(std::mem::take(&mut self.frames))
    }

    fn drain_output(&mut self, wait: Duration) -> Result<(), String> {
        let mut disconnected = false;
        loop {
            match self.rx.try_recv() {
                Ok(chunk) => self.parser.feed(&chunk, &mut self.frames),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if self.frames.is_empty() && !disconnected {
            match self.rx.recv_timeout(wait) {
                Ok(chunk) => {
                    self.parser.feed(&chunk, &mut self.frames);
                    while let Ok(chunk) = self.rx.try_recv() {
                        self.parser.feed(&chunk, &mut self.frames);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
            }
        }
        if disconnected && self.frames.is_empty() {
            return Err(format!("ffmpeg {} output closed", self.kind.name()));
        }
        Ok(())
    }
}

impl Drop for LinuxH264Encoder {
    fn drop(&mut self) {
        self.stop_child();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_access_units_and_marks_idr() {
        let mut parser = AnnexBParser::new(30, 0);
        let mut out = Vec::new();
        // SPS (7) + PPS (8) + IDR (5) + a non-IDR P slice (1).
        let stream = [
            0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88, 0, 0, 0, 1,
            0x41, 0x9a,
        ];
        parser.feed(&stream[..10], &mut out);
        parser.feed(&stream[10..], &mut out);
        parser.finish(&mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0].keyframe && out[0].idr);
        assert_eq!(out[0].slices, 1);
        assert!(!out[1].keyframe);
        assert_eq!(out[1].slices, 1);
        assert_eq!(out[0].pts_ms, 0);
        assert_eq!(out[1].pts_ms, 33);
    }

    #[test]
    fn parses_encoder_list() {
        let list = "Encoder h264_nvenc H.264 NVENC\n V..... h264_vaapi VAAPI\n";
        assert!(encoder_has(list, "h264_nvenc"));
        assert!(encoder_has(list, "h264_vaapi"));
        assert!(!encoder_has(list, "h264_qsv"));
    }
}
