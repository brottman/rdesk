//! Relay transport, implemented in `rdesk-core` so both the portable host and
//! the Windows service register with the relay. This wrapper only carries the
//! Tauri status, log, and error plumbing.

use std::sync::Arc;

use tauri::AppHandle;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use rdesk_core::io::BoxedIo;
use rdesk_core::relay::RelayHostEvents;

pub use rdesk_core::relay::{
    check, connect, list_devices, normalize_base, probe, test_registration, RelayCheck,
    RelayConfig, RelayDevice,
};

struct TauriRelayEvents {
    app: AppHandle,
}

impl RelayHostEvents for TauriRelayEvents {
    fn online(&self, online: bool) {
        crate::state::update_host_status(&self.app, |status| status.relay = online);
    }

    fn log(&self, message: String) {
        crate::state::log_event(&self.app, message);
    }

    fn error(&self, message: String) {
        crate::state::emit_host_error(&self.app, message);
    }
}

pub async fn host_loop(
    app: AppHandle,
    cfg: RelayConfig,
    id: String,
    port: u16,
    sessions: mpsc::Sender<(BoxedIo, String)>,
    cancel: CancellationToken,
) {
    let events = Arc::new(TauriRelayEvents { app });
    rdesk_core::relay::host_loop(
        cfg,
        id,
        rdesk_core::util::hostname(),
        rdesk_core::APP_VERSION.to_string(),
        port,
        sessions,
        cancel,
        events,
    )
    .await;
}
