# Third-party notices

Rottman Desk is an independent AGPL-3.0-or-later project. It depends on the following
open-source projects. This list is informational; the authoritative license text for
each dependency is shipped by its package.

## Application framework and UI

| Project | License | Use |
| --- | --- | --- |
| [Tauri](https://tauri.app/) | MIT / Apache-2.0 | Desktop shell, IPC, windowing |
| [React](https://react.dev/) | MIT | Webview UI |
| [React DOM](https://react.dev/) | MIT | Webview rendering |
| [Vite](https://vitejs.dev/) | MIT | Frontend build/dev server |
| [TypeScript](https://www.typescriptlang.org/) | Apache-2.0 | Type checking |
| [lucide-react](https://lucide.dev/) | ISC | UI icons |

## Rust engine

| Crate | License | Use |
| --- | --- | --- |
| `tokio` | MIT | Async runtime/networking |
| `tokio-tungstenite` | MIT / Apache-2.0 | Loopback viewer WebSocket and relay tunnel |
| `rustls` / `ring` | Apache-2.0 / MIT / ISC | TLS to the relay (`wss://`) |
| `futures-util` | MIT / Apache-2.0 | Async stream/sink adapters |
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
| `windows-sys` | MIT / Apache-2.0 | Win32 monitor enumeration and SendInput |
| `thiserror` | MIT / Apache-2.0 | Error types |
| `tokio-util` | MIT | Cancellation tokens |

## Reference material

RustDesk is a separate project by Purslane Tech Pte. Ltd., licensed under AGPL-3.0.
Rottman Desk is **not** a fork and does not include RustDesk source code or assets. The
public RustDesk source was consulted read-only for observed UI measurements (see
`docs/REA-SPEC.md`). RustDesk and its logos are trademarks of their owner; this project
is not affiliated with or endorsed by RustDesk.

REA (Reverse Engineer Anything) is a separate MIT-licensed project used locally for
analysis. It is not a runtime dependency of Rottman Desk.
