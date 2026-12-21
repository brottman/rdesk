//! Native rDesk desktop app written in pure Rust.
//!
//! This crate uses eframe/egui 0.37 and talks directly to `rdesk-core` for
//! hosting, viewing, discovery, and relay transport.

pub mod app;
pub mod buffers;
pub mod cli;
pub mod config;
pub mod frames;
pub mod host;
pub mod icons;
#[cfg(target_os = "linux")]
pub mod linux_service;
pub mod secrets;
pub mod service;
pub mod single_instance;
pub mod startup;
pub mod transfer;
pub mod tray;
pub mod updates;
pub mod viewer;

pub use app::RdeskApp;

pub fn run() -> eframe::Result<()> {
    // tokio-tungstenite enables rustls without selecting a process-wide crypto
    // provider; install ring before any relay (`wss://`) connection is opened.
    let _ = rustls::crypto::ring::default_provider().install_default();

    #[cfg(target_os = "linux")]
    if let Some(code) = linux_service::maybe_run_cli() {
        std::process::exit(code);
    }

    startup::stop_previous_instances();

    let instance = match single_instance::claim() {
        single_instance::Claim::Secondary => return Ok(()),
        single_instance::Claim::Primary(handle) => Some(handle),
    };

    let config_path = config::config_path();
    let persistence_path = config_path.parent().map(|dir| {
        let _ = std::fs::create_dir_all(dir);
        let key = config_path.to_string_lossy();
        let hash = config::sha256_hex(&key);
        let path = dir.join(format!("window-state-{}.ron", &hash[..16]));
        let legacy = dir.join(format!("egui-window-state-{}.ron", &hash[..16]));
        if !path.exists() && legacy.exists() {
            let _ = std::fs::rename(&legacy, &path);
        }
        path
    });

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("rDesk")
        .with_app_id("com.rdesk.desktop")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([760.0, 640.0]);
    if let Ok(icon) = image::load_from_memory(include_bytes!("../../../icons/128x128.png")) {
        let rgba = icon.to_rgba8();
        let (width, height) = rgba.dimensions();
        viewport = viewport.with_icon(std::sync::Arc::new(egui::IconData {
            rgba: rgba.into_raw(),
            width,
            height,
        }));
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        persistence_path,
        ..Default::default()
    };
    eframe::run_native(
        "rDesk",
        options,
        Box::new(move |cc| {
            app::install_theme(&cc.egui_ctx);
            Ok(Box::new(RdeskApp::new(cc, instance)))
        }),
    )
}

/// Keeps the native Windows caption solid instead of letting Windows 11 draw
/// its automatic Mica/backdrop material behind it.
#[cfg(windows)]
pub(crate) fn apply_opaque_title_bar() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_TEXT_COLOR,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

    static APPLIED: AtomicBool = AtomicBool::new(false);
    if APPLIED.load(Ordering::Relaxed) {
        return;
    }
    let title: Vec<u16> = "rDesk".encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if hwnd.is_null() {
        return;
    }

    const DWMSBT_NONE: u32 = 1;
    const CAPTION: u32 = 0x001e_1918;
    const TEXT: u32 = 0x00f8_f3f1;
    const BORDER: u32 = 0x0038_2f2d;
    let attributes = [
        (DWMWA_SYSTEMBACKDROP_TYPE as u32, DWMSBT_NONE),
        (DWMWA_CAPTION_COLOR as u32, CAPTION),
        (DWMWA_TEXT_COLOR as u32, TEXT),
        (DWMWA_BORDER_COLOR as u32, BORDER),
    ];
    for (attribute, value) in attributes {
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                attribute,
                &value as *const _ as *const std::ffi::c_void,
                std::mem::size_of_val(&value) as u32,
            );
        }
    }
    APPLIED.store(true, Ordering::Relaxed);
}

#[cfg(not(windows))]
pub(crate) fn apply_opaque_title_bar() {}
