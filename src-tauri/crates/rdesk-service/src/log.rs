use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn init(data_dir: &Path) {
    let dir = data_dir.join("logs");
    let _ = fs::create_dir_all(&dir);
    let _ = LOG_DIR.set(dir);
}

pub fn write(message: impl AsRef<str>) {
    let message = message.as_ref();
    let Some(dir) = LOG_DIR.get() else {
        eprintln!("{message}");
        return;
    };

    let path = dir.join("service.log");
    if fs::metadata(&path)
        .map(|meta| meta.len() > 512 * 1024)
        .unwrap_or(false)
    {
        let _ = fs::remove_file(dir.join("service.log.1"));
        let _ = fs::rename(&path, dir.join("service.log.1"));
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis())
        .unwrap_or(0);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{stamp} {message}");
    }
    eprintln!("{message}");
}
