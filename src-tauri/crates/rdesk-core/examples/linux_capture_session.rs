//! Smoke test for the Linux capture path. Run with:
//! `cargo run -p rdesk-core --example linux_capture_session`

use std::sync::Arc;
use std::time::Duration;

use rdesk_core::capture::{self, LiveSettings};
use rdesk_core::protocol::CaptureSettings;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let monitors = capture::list_monitors()?;
    eprintln!("monitors: {monitors:?}");
    let monitor = monitors.first().ok_or("no monitors")?;
    let live = Arc::new(LiveSettings::new(CaptureSettings::clamped(5, 72, 1600)));
    let mut session = capture::CaptureSession::start(monitor, live)?;
    let frames = session.take_frames().ok_or("no frame receiver")?;
    let frame = frames.recv_timeout(Duration::from_secs(10))?;
    eprintln!(
        "frame {}x{} (screen {}x{}) jpeg {} bytes",
        frame.width,
        frame.height,
        frame.screen_width,
        frame.screen_height,
        frame.jpeg.len()
    );
    std::fs::write("/tmp/opencode/rdesk-linux-frame.jpg", &frame.jpeg)?;
    session.stop();
    Ok(())
}
