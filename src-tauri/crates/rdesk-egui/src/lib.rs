//! Native egui rewrite of the rDesk desktop app.
//!
//! This crate is an alternative shell next to the existing Tauri app. The Tauri
//! code under `src-tauri/src` and `src/` is left untouched. This version uses
//! eframe/egui 0.37 and talks directly to `rdesk-core` for hosting, viewing,
//! discovery, and relay transport.

pub mod app;
pub mod config;
pub mod host;
pub mod icons;
#[cfg(target_os = "linux")]
pub mod linux_service;
pub mod secrets;
pub mod service;
pub mod single_instance;
pub mod transfer;
pub mod tray;
pub mod updates;
pub mod viewer;

pub use app::RdeskApp;

pub fn run() -> eframe::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(code) = linux_service::maybe_run_cli() {
        std::process::exit(code);
    }

    let instance = match single_instance::claim() {
        single_instance::Claim::Secondary => return Ok(()),
        single_instance::Claim::Primary(handle) => Some(handle),
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("rDesk")
            .with_app_id("com.rdesk.desktop")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 640.0])
            .with_maximized(true),
        renderer: eframe::Renderer::Glow,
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
