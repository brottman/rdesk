//! Throwaway benchmark for the capture encode path.
//! Run with: cargo run --release --example perf -p rdesk-core

use std::time::Instant;

use fast_image_resize::{
    images::Image, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
};
use jpeg_encoder::{ColorType, Encoder};

fn frame(width: usize, height: usize) -> Vec<u8> {
    let mut data = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) * 4;
            data[index] = (x % 256) as u8;
            data[index + 1] = (y % 256) as u8;
            data[index + 2] = ((x ^ y) % 256) as u8;
            data[index + 3] = 255;
        }
    }
    data
}

fn main() {
    let cases = [
        (1920usize, 1080usize, 45u8, 1280usize),
        (1920, 1080, 40, 1280),
        (1920, 1080, 50, 1920),
        (1920, 1080, 52, 1920),
        (1920, 1080, 55, 1920),
        (1920, 1080, 62, 1920),
        (1920, 1080, 52, 1600),
        (1920, 1080, 55, 1600),
        (1920, 1080, 62, 1600),
        (1600, 900, 62, 1600),
        (1280, 720, 45, 1280),
        (1920, 1080, 80, 1920),
    ];

    for (width, height, quality, target_width) in cases {
        let target_height = height * target_width / width;
        let data = frame(width, height);
        let source = Image::from_vec_u8(width as u32, height as u32, data, PixelType::U8x4).unwrap();

        for algorithm in [
            ResizeAlg::Convolution(FilterType::Lanczos3),
            ResizeAlg::Convolution(FilterType::Bilinear),
            ResizeAlg::Interpolation(FilterType::Bilinear),
        ] {
            let mut resize_total = 0.0;
            let runs = 5;
            for _ in 0..runs {
                let started = Instant::now();
                let mut destination =
                    Image::new(target_width as u32, target_height as u32, PixelType::U8x4);
                Resizer::new()
                    .resize(
                        &source,
                        &mut destination,
                        Some(&ResizeOptions {
                            algorithm,
                            mul_div_alpha: false,
                            ..ResizeOptions::default()
                        }),
                    )
                    .unwrap();
                resize_total += started.elapsed().as_secs_f64() * 1000.0;
            }
            let mut encode_total = 0.0;
            let mut jpeg = Vec::new();
            let started = Instant::now();
            let mut destination =
                Image::new(target_width as u32, target_height as u32, PixelType::U8x4);
            Resizer::new()
                .resize(
                    &source,
                    &mut destination,
                    Some(&ResizeOptions {
                        algorithm,
                        mul_div_alpha: false,
                        ..ResizeOptions::default()
                    }),
                )
                .unwrap();
            encode_total += started.elapsed().as_secs_f64() * 1000.0;
            let started = Instant::now();
            Encoder::new(&mut jpeg, quality)
                .encode(
                    destination.buffer(),
                    target_width as u16,
                    target_height as u16,
                    ColorType::Bgra,
                )
                .unwrap();
            encode_total = started.elapsed().as_secs_f64() * 1000.0;
            println!(
                "{width}x{height} q{quality} -> {target_width}x{target_height} {algorithm:?}: resize {:.1} ms, encode {:.1} ms, {} KB",
                resize_total / runs as f64,
                encode_total,
                jpeg.len() / 1024
            );
        }
    }
}
