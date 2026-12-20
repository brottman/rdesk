# Third-party notices

rDesk is an independent project. It depends on the following
open-source projects. This list is informational; the authoritative license text for
each dependency is shipped by its package.

## Application framework and UI

| Project | License | Use |
| --- | --- | --- |
| [egui / eframe](https://github.com/emilk/egui) | MIT / Apache-2.0 | Native desktop UI and windowing |
| [tray-icon](https://github.com/tauri-apps/tray-icon) | MIT / Apache-2.0 | Desktop tray integration |
| [OpenH264](https://github.com/cisco/openh264) | BSD-2-Clause | H.264 video decoding and encoding |
| [rfd](https://github.com/PolyMeilex/rfd) | MIT | Native file dialogs |
| [Lucide](https://lucide.dev/) | ISC | UI icon geometry |

## Rust engine

| Crate | License | Use |
| --- | --- | --- |
| `tokio` | MIT | Async runtime/networking |
| `tokio-tungstenite` | MIT / Apache-2.0 | Relay tunnel WebSocket |
| `rustls` / `ring` | Apache-2.0 / MIT / ISC | TLS to the relay (`wss://`) |
| `ureq` | MIT / Apache-2.0 | GitHub update checks and downloads |
| `aes-gcm` | MIT / Apache-2.0 | Record encryption |
| `x25519-dalek` | BSD-3-Clause | Ephemeral approval key agreement |
| `hkdf` | MIT / Apache-2.0 | Approval session key derivation |
| `pbkdf2` / `hmac` / `sha2` | MIT / Apache-2.0 | Password derivation and proof |
| `rand` | MIT / Apache-2.0 | Salts, IDs, passwords, nonces |
| `serde` / `serde_json` | MIT / Apache-2.0 | Configuration and control messages |
| `base64` | MIT / Apache-2.0 | Encoding DPAPI ciphertext at rest |
| `jpeg-encoder` | MIT / Apache-2.0; IJG terms | JPEG frame encoding |
| `fast_image_resize` | MIT / Apache-2.0 | SIMD image resizing |
| `windows-capture` | MIT | Windows Graphics Capture integration |
| `windows-sys` | MIT / Apache-2.0 | Win32 APIs and DWM/input helpers |
| `thiserror` | MIT / Apache-2.0 | Error types |
| `tokio-util` | MIT | Cancellation tokens |

## Reference material

RustDesk is a separate project by Purslane Tech Pte. Ltd. rDesk is **not** a fork and
does not include RustDesk source code or assets. The public RustDesk source was consulted
read-only for observed UI measurements. RustDesk and its logos are trademarks of their
owner; this project is not affiliated with or endorsed by RustDesk.
