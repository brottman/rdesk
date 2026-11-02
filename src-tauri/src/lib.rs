mod address_book;
mod commands;
mod config;
mod engine;
mod secrets;
#[cfg_attr(windows, path = "service_client.rs")]
#[cfg_attr(not(windows), path = "service_client_stub.rs")]
mod service_client;
mod state;
mod updates;
pub use rdesk_core::util;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // tokio-tungstenite enables rustls without selecting a crypto provider.
    // Install one before any relay (`wss://`) connection is attempted.
    let _ = rustls::crypto::ring::default_provider().install_default();

    #[cfg(windows)]
    engine::capture::enable_dpi_awareness();

    tauri::Builder::default()
        // Restore the last window size, position, and maximized/fullscreen
        // state, and save it again when the window closes. The window starts
        // hidden (see tauri.conf.json) so the plugin can apply the saved
        // geometry before it is shown, avoiding a flash at the default size.
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .setup(|app| {
            let state = state::AppState::new(app.handle()).map_err(std::io::Error::other)?;
            app.manage(state);
            let service = service_client::ServiceClient::start(app.handle().clone());
            app.manage(service);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::restart_service,
            commands::get_local_info,
            commands::test_relay,
            commands::list_relay_devices,
            commands::list_monitors,
            commands::start_host,
            commands::stop_host,
            commands::get_host_status,
            commands::set_host_input_enabled,
            commands::set_password,
            commands::regenerate_password,
            commands::regenerate_id,
            commands::discover_peers,
            commands::contact_peer,
            commands::connect_peer,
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
            commands::touch_address_entry,
            updates::check_for_update,
            updates::download_update,
            updates::install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running rdesk");
}
