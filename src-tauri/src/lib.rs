mod address_book;
mod commands;
mod config;
mod engine;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod indicator;
mod secrets;
#[cfg_attr(windows, path = "service_client.rs")]
#[cfg_attr(not(windows), path = "service_client_stub.rs")]
mod service_client;
#[cfg(any(target_os = "android", target_os = "ios"))]
mod platform;
mod startup;
mod state;
#[cfg(target_os = "linux")]
pub mod linux_service;
/// Desktop tray icon. Mobile has no tray, so it is compiled out there.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod tray;
/// Shape of `check_for_update`, shared by both update implementations.
mod update_check;
#[cfg_attr(any(target_os = "android", target_os = "ios"), path = "updates_mobile.rs")]
mod updates;
pub use rdesk_core::util;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // A panic on a phone leaves no console behind, so record one before
    // anything else can fail.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    platform::install_crash_logging();

    // tokio-tungstenite enables rustls without selecting a crypto provider.
    // Install one before any relay (`wss://`) connection is attempted.
    let _ = rustls::crypto::ring::default_provider().install_default();

    #[cfg(windows)]
    engine::capture::enable_dpi_awareness();

    // Replace any older interactive copy before Tauri's single-instance
    // plugin can hand focus back to it.
    startup::stop_previous_instances();

    // Restore the last window size, position, and maximized/fullscreen state,
    // and save it again when the window closes. The window starts hidden (see
    // tauri.conf.json) so the plugin can apply the saved geometry before it is
    // shown, avoiding a flash at the default size. Desktop only: the plugin has
    // no mobile implementation, and Android owns the one window's size.
    let builder = tauri::Builder::default();
    // Single-instance must be the first plugin registered. A second launch
    // focuses the running UI (which may be hidden in the tray) instead of
    // opening a duplicate window and tray icon.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
        tray::show_window(app);
    }));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder =
        builder.plugin(tauri_plugin_window_state::Builder::default().build());

    builder
        .setup(|app| {
            let state = state::AppState::new(app.handle()).map_err(std::io::Error::other)?;
            app.manage(state);
            #[cfg(any(target_os = "android", target_os = "ios"))]
            platform::setup(app.handle());
            let service = service_client::ServiceClient::start(app.handle().clone());
            app.manage(service);
            // A missing tray host (some Linux desktops) leaves close-to-quit
            // behavior intact; hosting itself never depends on the tray. On
            // Linux the tray-icon crate dlopens libappindicator and *panics*
            // when it is absent (e.g. a bare Nix store path), so catch that
            // and continue without a tray instead of crashing at startup.
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tray::install(app.handle())
            })) {
                Ok(Ok(())) => {}
                Ok(Err(err)) => eprintln!("rdesk: tray icon unavailable: {err}"),
                Err(_) => eprintln!(
                    "rdesk: tray icon unavailable (libappindicator not found); continuing without tray"
                ),
            }
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                apply_opaque_title_bar(&window);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let app = window.app_handle();
                    if let Some(state) = app.try_state::<crate::state::AppState>() {
                        let minimize = state.tray_active.load(std::sync::atomic::Ordering::Relaxed)
                            && !state
                                .tray_quitting
                                .load(std::sync::atomic::Ordering::Relaxed)
                            && state.config().minimize_to_tray;
                        if minimize {
                            api.prevent_close();
                            let _ = window.hide();
                            if !state
                                .tray_hint_shown
                                .swap(true, std::sync::atomic::Ordering::Relaxed)
                            {
                                use tauri::Emitter;
                                let _ = app.emit("tray-minimized", ());
                            }
                        }
                    }
                }
            }
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            commands::set_tray_status,
            commands::set_window_title,
            commands::set_connection_indicator,
            commands::get_connection_indicator,
            commands::get_config,
            commands::save_config,
            commands::restart_service,
            commands::install_update_now,
            commands::get_local_info,
            commands::test_relay,
            commands::list_relay_devices,
            commands::list_monitors,
            commands::start_host,
            commands::stop_host,
            commands::get_host_status,
            commands::set_password,
            commands::set_master_password,
            commands::regenerate_password,
            commands::regenerate_id,
            commands::discover_peers,
            commands::contact_peer,
            commands::wake_on_lan,
            commands::lookup_mac,
            commands::connect_peer,
            commands::connect_tool_peer,
            commands::request_remote_update,
            commands::request_remote_restart,
            commands::request_remote_windows_update,
            commands::send_password_proof,
            commands::disconnect_peer,
            commands::respond_connection_request,
            commands::list_saved_devices,
            commands::save_device_password,
            commands::get_saved_password,
            commands::forget_device_password,
            commands::list_device_logins,
            commands::get_device_login,
            commands::save_device_login,
            commands::forget_device_login,
            commands::list_address_book,
            commands::save_address_entry,
            commands::delete_address_entry,
            commands::read_clipboard,
            commands::write_clipboard,
            commands::pick_save_path,
            commands::write_file_chunk,
            commands::local_file_info,
            commands::list_local_directory,
            commands::read_local_file_chunk,
            commands::begin_file_download,
            commands::append_file_download,
            commands::append_file_download_chunks,
            commands::finish_file_download,
            commands::abort_file_download,
            commands::touch_address_entry,
            updates::check_for_update,
            updates::download_update,
            updates::install_update,
        ])
        .run(tauri::generate_context!())
        .map_err(|error| {
            // `run` returning an error means the runtime could not start (a
            // missing activity, a bad asset URI, a webview failure). Report it
            // through the crash log instead of aborting with no trace.
            #[cfg(any(target_os = "android", target_os = "ios"))]
            platform::record("rdesk failed to start", &error.to_string());
            error
        })
        .expect("error while running rdesk");
}

/// Keeps the native caption solid instead of letting Windows 11 draw its
/// automatic Mica/backdrop material behind it. The client area is already
/// painted by the webview; this only touches the non-client title bar.
#[cfg(windows)]
fn apply_opaque_title_bar(window: &tauri::WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR,
        DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR,
    };

    // `DWMSBT_NONE`: no system backdrop behind the title bar.
    const DWMSBT_NONE: u32 = 1;
    // DWM colors are COLORREF: 0x00BBGGRR.
    const CAPTION: u32 = 0x001e_1918; // #18191e
    const TEXT: u32 = 0x00f8_f3f1; // #f1f3f8
    const BORDER: u32 = 0x0038_2f2d; // #2d2f38

    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let attributes = [
        (DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE),
        (DWMWA_CAPTION_COLOR, CAPTION),
        (DWMWA_TEXT_COLOR, TEXT),
        (DWMWA_BORDER_COLOR, BORDER),
    ];
    for (attribute, value) in attributes {
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd.0,
                attribute as u32,
                &value as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}
