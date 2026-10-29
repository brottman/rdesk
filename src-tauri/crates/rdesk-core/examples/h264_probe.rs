//! Standalone Media Foundation H.264 encoder probe.
//!
//! Build with:
//!   cargo build -p rdesk-core --release --example h264_probe
//!
//! Run with optional `width height fps frames` arguments. The Annex B stream is
//! written to the temp directory so it can be inspected or played.

#[cfg(windows)]
fn main() {
    use rdesk_core::video::{H264Config, H264Encoder};
    use std::time::Instant;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let args: Vec<String> = std::env::args().collect();
    let width: u32 = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(1280);
    let height: u32 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(720);
    let fps: u32 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(30);
    let frames: u32 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(60);
    let bitrate: u32 = args
        .get(5)
        .and_then(|v| v.parse().ok())
        .unwrap_or(8_000_000);

    let config = H264Config {
        width,
        height,
        fps,
        bitrate,
    };
    let mut encoder = match H264Encoder::new(config) {
        Ok(encoder) => encoder,
        Err(err) => {
            eprintln!("H.264 encoder unavailable: {err}");
            std::process::exit(2);
        }
    };
    println!(
        "encoder: {} (hardware={}, {}x{} @ {} fps, {} kbps)",
        encoder.backend_name(),
        encoder.is_hardware(),
        encoder.width(),
        encoder.height(),
        fps,
        bitrate / 1000
    );

    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let mut stream = Vec::new();
    let mut keyframes = 0usize;
    let mut encoded_frames = 0usize;
    let mut encode_ms = 0.0f64;
    let mut worst_ms = 0.0f64;
    let started = Instant::now();

    for frame in 0..frames {
        fill_test_pattern(&mut bgra, width, height, frame);
        let encode_started = Instant::now();
        match encoder.encode(&bgra, frame == 0) {
            Ok(output) => {
                let elapsed = encode_started.elapsed().as_secs_f64() * 1000.0;
                encode_ms += elapsed;
                worst_ms = worst_ms.max(elapsed);
                for item in output {
                    if item.keyframe {
                        keyframes += 1;
                    }
                    if item.keyframe || frame % 15 == 0 {
                        println!(
                            "  frame {:>3}: key={} {:>7} bytes, pts {} ms, encode {:.2} ms",
                            frame,
                            item.keyframe,
                            item.data.len(),
                            item.pts_ms,
                            elapsed
                        );
                    }
                    stream.extend_from_slice(&item.data);
                    encoded_frames += 1;
                }
            }
            Err(err) => {
                eprintln!("encode failed at frame {frame}: {err}");
                std::process::exit(3);
            }
        }
    }

    let path = std::env::temp_dir().join(format!("rdesk-h264-{width}x{height}.h264"));
    if let Err(err) = std::fs::write(&path, &stream) {
        eprintln!("could not write {}: {err}", path.display());
    }
    println!(
        "summary: {} encoded frames, {} keyframes, {} KB, avg {:.2} ms, worst {:.2} ms, wall {:.2} s",
        encoded_frames,
        keyframes,
        stream.len() / 1024,
        if frames > 0 { encode_ms / frames as f64 } else { 0.0 },
        worst_ms,
        started.elapsed().as_secs_f64()
    );
    println!("stream: {}", path.display());
}

#[cfg(windows)]
fn fill_test_pattern(bgra: &mut [u8], width: u32, height: u32, frame: u32) {
    let width = width as usize;
    let height = height as usize;
    let bar = (frame as usize * 7) % width;
    for y in 0..height {
        for x in 0..width {
            let band = x * 8 / width;
            let (mut r, mut g, mut b) = match band {
                0 => (235, 235, 235),
                1 => (235, 235, 16),
                2 => (16, 235, 235),
                3 => (16, 235, 16),
                4 => (235, 16, 235),
                5 => (235, 16, 16),
                6 => (16, 16, 235),
                _ => (16, 16, 16),
            };
            // A moving bar and a diagonal gradient force real inter-frame work.
            if x >= bar && x < bar + 48 {
                r = 255;
                g = 255;
                b = 255;
            }
            let shade = ((x + y + frame as usize * 3) % 256) as u8;
            r = ((r as u16 + shade as u16) / 2) as u8;
            g = ((g as u16 + shade as u16) / 2) as u8;
            b = ((b as u16 + shade as u16) / 2) as u8;
            let index = (y * width + x) * 4;
            bgra[index] = b;
            bgra[index + 1] = g;
            bgra[index + 2] = r;
            bgra[index + 3] = 255;
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The H.264 probe is Windows-only.");
    std::process::exit(2);
}
