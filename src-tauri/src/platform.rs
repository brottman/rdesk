//! Android/iOS specific setup.
//!
//! A phone has no window decorations, and Tauri's mobile activity is
//! edge-to-edge, so rDesk's own dark theme is what the user sees behind the
//! status bar and gesture pill.

use std::path::PathBuf;
use std::sync::Mutex;

use tauri::Manager;

/// Where `install_crash_logging` writes, once an `AppHandle` exists. A panic can
/// happen before that, which is why the path is optional.
static CRASH_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn setup(app: &tauri::AppHandle) {
    if let Ok(dir) = app.path().app_config_dir() {
        *CRASH_DIR.lock().expect("crash dir lock poisoned") = Some(dir);
    }

    #[cfg(target_os = "android")]
    {
        use tauri::window::Color;

        if let Some(window) = app.get_webview_window("main") {
            // Match `--bg` in styles.css so there is no white flash before the
            // webview paints on a slow device.
            let _ = window.set_background_color(Some(Color(24, 25, 30, 255)));
        }
    }
}

/// Record panics in `crash.log` inside the app config directory.
///
/// A release build on a phone has no console, so a panic is otherwise a silent
/// exit with no way to find out what happened. The file is appended on every
/// panic and can be read with `adb shell run-as com.rdesk.desktop cat ...`.
pub fn install_crash_logging() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;

        let dir = CRASH_DIR
            .lock()
            .expect("crash dir lock poisoned")
            .clone();
        let path = dir.map(|dir| dir.join("crash.log"));

        // Without a directory yet, Android's own log is the only record.
        if let Some(path) = path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(file, "--- {} ---", crate::util::now_ms());
                let _ = writeln!(file, "{info}");
                if let Some(location) = info.location() {
                    let _ = writeln!(file, "at {}:{}", location.file(), location.line());
                }
                let _ = file.flush();
            }
        }
        default_hook(info);
    }));
}

/// Append a one-line diagnostic to `crash.log`. Used for errors that are
/// returned rather than panicked, which would otherwise leave no trace.
pub fn record(context: &str, detail: &str) {
    use std::io::Write;

    let dir = CRASH_DIR.lock().expect("crash dir lock poisoned").clone();
    let Some(dir) = dir else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("crash.log"))
    {
        let _ = writeln!(file, "--- {} ---", crate::util::now_ms());
        let _ = writeln!(file, "{context}: {detail}");
        let _ = file.flush();
    }
}
