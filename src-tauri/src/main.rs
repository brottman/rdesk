#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    if let Some(code) = rdesk_lib::linux_service::maybe_run_cli() {
        std::process::exit(code);
    }
    rdesk_lib::run()
}
