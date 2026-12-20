//! Background JPEG frame decoder for the viewer.
//!
//! The egui UI thread should only blit decoded pixels and upload textures.
//! Each session keeps one decoder thread; a frame is decoded off-thread and the
//! resulting RGBA buffer is sent back to the UI. Full-frame replacements bump
//! the session epoch so stale in-flight decodes are ignored.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use rdesk_core::protocol::{
    FRAME_FLAG_MULTI, FRAME_FLAG_PARTIAL, FRAME_HEADER_LEN, FRAME_MAGIC,
};

pub struct DecodeJob {
    pub epoch: u64,
    pub bytes: Vec<u8>,
    pub has_canvas: bool,
}

pub struct DecodeResult {
    pub epoch: u64,
    pub frame: DecodedFrame,
    /// JPEG decode time in milliseconds.
    pub decode_ms: f32,
}

pub enum DecodedFrame {
    Full {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    Crop {
        width: u32,
        height: u32,
        x: u32,
        y: u32,
        screen_width: u32,
        screen_height: u32,
        rgba: Vec<u8>,
    },
    Multi {
        screen_width: u32,
        screen_height: u32,
        crops: Vec<DecodedCrop>,
    },
    Invalid,
}

pub struct DecodedCrop {
    pub width: u32,
    pub height: u32,
    pub x: u32,
    pub y: u32,
    pub rgba: Vec<u8>,
}

pub struct FrameDecoder {
    jobs: Option<Sender<DecodeJob>>,
    results: Receiver<DecodeResult>,
    thread: Option<JoinHandle<()>>,
}

impl FrameDecoder {
    pub fn spawn(ctx: egui::Context) -> Option<Self> {
        let (job_tx, job_rx) = mpsc::channel::<DecodeJob>();
        let (result_tx, result_rx) = mpsc::channel::<DecodeResult>();
        let handle = thread::Builder::new()
            .name("rdesk-jpeg-decode".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let result = decode_job(job);
                    if result_tx.send(result).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self {
            jobs: Some(job_tx),
            results: result_rx,
            thread: Some(handle),
        })
    }

    pub fn submit(&self, job: DecodeJob) -> bool {
        self.jobs.as_ref().is_some_and(|tx| tx.send(job).is_ok())
    }

    pub fn drain(&self) -> Vec<DecodeResult> {
        let mut results = Vec::new();
        while let Ok(result) = self.results.try_recv() {
            results.push(result);
        }
        results
    }
}

impl Drop for FrameDecoder {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

pub fn decode_job(job: DecodeJob) -> DecodeResult {
    let started = Instant::now();
    let frame = decode_bytes(&job.bytes, job.has_canvas);
    DecodeResult {
        epoch: job.epoch,
        frame,
        decode_ms: started.elapsed().as_secs_f32() * 1000.0,
    }
}

fn decode_bytes(bytes: &[u8], has_canvas: bool) -> DecodedFrame {
    let has_header = bytes.len() >= FRAME_HEADER_LEN
        && u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == FRAME_MAGIC;
    if !has_header {
        return match decode_rgba(bytes) {
            Some((width, height, rgba)) => DecodedFrame::Full {
                width,
                height,
                rgba,
            },
            None => DecodedFrame::Invalid,
        };
    }
    let flags = bytes[4];
    let partial = flags & FRAME_FLAG_PARTIAL != 0;
    let multi = flags & FRAME_FLAG_MULTI != 0;
    let screen_width = u16::from_be_bytes([bytes[14], bytes[15]]) as u32;
    let screen_height = u16::from_be_bytes([bytes[16], bytes[17]]) as u32;
    if multi {
        if !has_canvas
            || screen_width == 0
            || screen_height == 0
            || bytes.len() < FRAME_HEADER_LEN + 2
        {
            return DecodedFrame::Invalid;
        }
        let count = u16::from_be_bytes([
            bytes[FRAME_HEADER_LEN],
            bytes[FRAME_HEADER_LEN + 1],
        ]) as usize;
        let mut offset = FRAME_HEADER_LEN + 2;
        let mut crops = Vec::new();
        for _ in 0..count {
            if offset + 12 > bytes.len() {
                break;
            }
            let x = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]) as u32;
            let y = u16::from_be_bytes([bytes[offset + 2], bytes[offset + 3]]) as u32;
            let length = u32::from_be_bytes([
                bytes[offset + 8],
                bytes[offset + 9],
                bytes[offset + 10],
                bytes[offset + 11],
            ]) as usize;
            offset += 12;
            if length == 0 || offset + length > bytes.len() {
                break;
            }
            if let Some((width, height, rgba)) =
                decode_rgba(&bytes[offset..offset + length])
            {
                crops.push(DecodedCrop {
                    width,
                    height,
                    x,
                    y,
                    rgba,
                });
            }
            offset += length;
        }
        if crops.is_empty() {
            return DecodedFrame::Invalid;
        }
        DecodedFrame::Multi {
            screen_width,
            screen_height,
            crops,
        }
    } else if partial {
        if !has_canvas
            || screen_width == 0
            || screen_height == 0
            || bytes.len() < FRAME_HEADER_LEN
        {
            return DecodedFrame::Invalid;
        }
        let x = u16::from_be_bytes([bytes[6], bytes[7]]) as u32;
        let y = u16::from_be_bytes([bytes[8], bytes[9]]) as u32;
        match decode_rgba(&bytes[FRAME_HEADER_LEN..]) {
            Some((width, height, rgba)) => DecodedFrame::Crop {
                width,
                height,
                x,
                y,
                screen_width,
                screen_height,
                rgba,
            },
            None => DecodedFrame::Invalid,
        }
    } else {
        match decode_rgba(&bytes[FRAME_HEADER_LEN..]) {
            Some((width, height, rgba)) => DecodedFrame::Full {
                width,
                height,
                rgba,
            },
            None => DecodedFrame::Invalid,
        }
    }
}

fn decode_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let image = image::load_from_memory(bytes).ok()?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some((width, height, rgba.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Jpeg,
            )
            .expect("jpeg");
        bytes
    }

    #[test]
    fn decodes_raw_jpeg_without_header() {
        let job = DecodeJob {
            epoch: 1,
            bytes: jpeg(4, 4),
            has_canvas: false,
        };
        let result = decode_job(job);
        match result.frame {
            DecodedFrame::Full { width, height, .. } => {
                assert_eq!((width, height), (4, 4));
            }
            _ => panic!("expected full frame"),
        }
    }

    fn partial_frame(
        jpeg: &[u8],
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        screen_width: u16,
        screen_height: u16,
    ) -> Vec<u8> {
        let mut frame = Vec::with_capacity(FRAME_HEADER_LEN + jpeg.len());
        frame.extend_from_slice(&FRAME_MAGIC.to_be_bytes());
        frame.push(FRAME_FLAG_PARTIAL);
        frame.push(0);
        for value in [x, y, width, height, screen_width, screen_height] {
            frame.extend_from_slice(&value.to_be_bytes());
        }
        frame.extend_from_slice(jpeg);
        frame
    }

    #[test]
    fn parses_partial_crops() {
        let frame = partial_frame(&jpeg(4, 4), 2, 3, 4, 4, 8, 8);
        let job = DecodeJob {
            epoch: 1,
            bytes: frame,
            has_canvas: true,
        };
        match decode_job(job).frame {
            DecodedFrame::Crop {
                width,
                height,
                x,
                y,
                screen_width,
                screen_height,
                ..
            } => assert_eq!(
                (width, height, x, y, screen_width, screen_height),
                (4, 4, 2, 3, 8, 8)
            ),
            _ => panic!("expected crop"),
        }
    }

    #[test]
    fn skips_partial_without_canvas() {
        let frame = partial_frame(&jpeg(4, 4), 2, 3, 4, 4, 8, 8);
        let job = DecodeJob {
            epoch: 1,
            bytes: frame,
            has_canvas: false,
        };
        assert!(matches!(decode_job(job).frame, DecodedFrame::Invalid));
    }
}
