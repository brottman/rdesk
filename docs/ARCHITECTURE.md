# Architecture

> Windows and Linux are both supported hosts. Linux capture (KWin ScreenShot2, GNOME
> Shell, wlroots `grim`, X11 RandR/XGetImage), hardware H.264, and the systemd
> pre-login service are documented in [LINUX.md](LINUX.md).

## Overview

rDesk has two roles in one Tauri application:

- **Host** — listens on TCP, authenticates a viewer, captures a display, streams JPEG
  frames, and applies input events. It can also register with a relay over an outbound
  connection.
- **Viewer** — connects to a host directly or through the relay, decrypts frames,
  displays them to the React webview over a loopback WebSocket, and forwards input
  toward the host.

```text
┌───────────────────────────── Tauri process ─────────────────────────────┐
│                                                                         │
│  React webview (src/)                                                   │
│   home / settings / viewer <canvas>                                     │
│        │ invoke commands                         │ binary WS frames      │
│        ▼                                         ▼                      │
│  Tauri commands (commands.rs)  ──────────►  client::run bridge          │
│        │                                           │                    │
│        │ host lifecycle                            │ AES-GCM records     │
│        ▼                                           ▼                    │
│  host::run ──► capture (DXGI/WGC/GDI) ──► JPEG ──► TCP ◄──► TCP ──► viewer │
│        │              │                        input events              │
│        └──► discovery UDP                      │                       │
│                                                ▼                       │
│                                          input::InputState (SendInput) │
└─────────────────────────────────────────────────────────────────────────┘
```

## Source map

| Path | Responsibility |
| --- | --- |
| `src/App.tsx` | Boot, config, host/viewer state, Tauri event wiring |
| `src/pages/HomePage.tsx` | Device credentials, host control, connect form, nearby/recent |
| `src/pages/SettingsPage.tsx` | Local configuration and security/network/streaming UI |
| `src/pages/ViewerPage.tsx` | WebSocket, canvas rendering, input capture, sign-in controls, session chrome |
| `src/lib/api.ts` | Typed `invoke` wrappers |
| `src-tauri/src/commands.rs` | Public command boundary and runtime lifecycle |
| `src-tauri/src/config.rs` | Config file, validation, ID/password generation |
| `src-tauri/src/secrets.rs` | DPAPI-encrypted saved viewer passwords and Windows sign-ins |
| `src-tauri/src/state.rs` | Shared runtime state, handles, event emitters |
| `src-tauri/src/linux_service.rs` | Linux systemd daemon, logind session discovery, per-viewer session helper |
| `src-tauri/crates/rdesk-core/src/capture_linux.rs` | KWin/GNOME/grim/X11 capture, monitor enumeration, Linux H.264 pipeline |
| `src-tauri/crates/rdesk-core/src/video_linux.rs` | FFmpeg hardware H.264 encoder pipe and Annex B access-unit parser |
| `src-tauri/crates/rdesk-core/src/crypto.rs` | X25519/HKDF approval, password fallback, record framing |
| `src-tauri/crates/rdesk-core/src/protocol.rs` | Versioned JSON messages, settings, frame and dirty-region types |
| `src-tauri/src/engine/discovery.rs` | UDP announcements and peer scans |
| `src-tauri/crates/rdesk-core/src/capture.rs` | Monitor enumeration, DXGI/WGC/GDI capture, dirty-region crops |
| `src-tauri/crates/rdesk-core/src/video.rs` | Media Foundation H.264 encoder, NV12 conversion, async MFT event pump |
| `src-tauri/crates/rdesk-core/src/host.rs` | Host session engine: handshake, capture, stream, input |
| `src-tauri/crates/rdesk-core/src/events.rs` | Host status/approval boundary implemented by the app or agent |
| `src-tauri/crates/rdesk-core/src/io.rs` | Transport-agnostic session stream (`BoxedIo`) |
| `src-tauri/src/engine/host.rs` | Portable listener, session spawning, discovery/relay orchestration |
| `src-tauri/src/engine/client.rs` | Viewer TCP/relay connection and local WebSocket bridge |
| `src-tauri/src/engine/relay.rs` | Relay URL handling, host registration, session tunnels |
| `src-tauri/crates/rdesk-core/src/display.rs` | Host display-mode selection and restore |
| `src-tauri/crates/rdesk-core/src/input.rs` | Win32 `SendInput` mapping, text/sign-in typing, and state |
| `src-tauri/crates/rdesk-core/src/sas.rs` | `SendSAS` and the `SoftwareSASGeneration` policy check |
| `relay/` | Standalone reverse-tunnel relay server (separate crate) |

The protocol, crypto, capture, display, and input modules live in the Tauri-free
`rdesk-core` crate (`src-tauri/crates/rdesk-core`, a workspace member). The app
re-exports them under `crate::engine`, so the service and session agent can reuse
the same code without the Tauri runtime. See `SERVICE.md` for the service plan.

## Transport

### Connection

1. The host binds `0.0.0.0:<hostPort>` (default `47100`).
2. The viewer resolves an ID via UDP discovery, then the relay, or parses `IP[:port]`.
3. **Contact:** the viewer opens TCP, reads the host's unauthenticated 58-byte intro
   (protocol version, salt, host ephemeral public key), validates the magic/version, and
   disconnects. This confirms the endpoint is reachable and is an rDesk host. No
   password or key material is sent.
4. The viewer reconnects and chooses an authentication mode:
   - **Approval** (default): ephemeral X25519 key agreement, a host Accept/Deny prompt,
     and a verification code shown on both screens.
   - **Password fallback**: the existing PBKDF2/HMAC proof.
5. The host sends an encrypted `Hello`.
6. The viewer opens a one-shot loopback WebSocket; on accept the viewer sends `Start`
   with frame settings and its hostname.
7. The host starts capture and streams full frames plus, when the viewer asks, dirty-region
   crops.

TCP is used directly on the LAN. `TCP_NODELAY` is enabled. When a 9-digit ID is not
found on the LAN and a relay is configured, the same protocol runs inside a relayed
byte stream instead; see [Relay transport](#relay-transport).

### Relay transport

The relay is optional and off unless `relay_url` is set. It exists so a host behind NAT
can accept sessions without an inbound port. The relay never participates in the
rDesk handshake: it forwards bytes.

```text
Host                                              Relay                         Viewer
  GET /host?id=...  (outbound wss, control)  <---->  register
  GET /data?token=...  (outbound wss, data)  <---->  splice  <-----------------> GET /connect?id=...
```

1. `relay::host_loop` dials `/host?id=<id>` with `Authorization: Bearer <secret>` and
   waits for `{"t":"ready"}`. It reconnects with 1–30 s exponential backoff. The host
   status field `relay` shows whether the registration is live.
2. A viewer resolves an ID: LAN discovery first, then `/presence?id=<id>` as the
   contact preflight. Presence only reports registration; it does not open a session.
3. The viewer dials `/connect?id=<id>` and waits. The relay allocates a single-use
   24-byte token and pushes `{"t":"session","token":...}` to the host's control channel.
4. The host dials `/data?token=...`, the relay sends `{"t":"attached"}` to both data
   sockets, and then splices binary WebSocket messages. Everything after that point is
   the normal rDesk intro, handshake, and encrypted records.
5. One viewer per ID at a time, matching the app's single-session limit. The viewer is
   told `{"t":"error","message":...}` for offline, busy, or expired sessions.

Both direct TCP and relayed sessions are adapted to the same `BoxedIo`
(`Box<dyn AsyncStream>`) before `client::connect` / `host::session`, so the crypto and
record code is transport-agnostic. The WebSocket is bridged to a `DuplexStream` with
64 KiB chunks; records keep their own framing and ordering. The relay requires a shared
`RELAY_SECRET`, which travels over TLS; see [`relay/README.md`](../relay/README.md).

### Intro and authentication modes

The first 58 bytes are plaintext. Protocol markers are wire constants, not branding:
`RTMNDESK`, `ROTTMANDESK_DISCOVERY_V1`, and the `-v1` context strings. The handshake
version was reset to 1 because no earlier protocol version was ever released, so
there are no older builds to stay compatible with.

```text
magic[8]      = "RTMNDESK"
version       = u16 BE (1)
salt          = 16 random bytes
host_public   = 32-byte X25519 ephemeral public key
```

The viewer sends a one-byte mode:

#### Approval mode (1)

```text
viewer_public  = 32-byte X25519 ephemeral public key
viewer_confirm = HMAC-SHA256(key, "rottmandesk-confirm-v1" || "viewer" || host_public || viewer_public)
```

Both sides derive:

```text
shared = X25519(ephemeral_secret, peer_public)
key    = HKDF-SHA256(shared, salt, "rottmandesk-approval-v1", 32 bytes)
```

The host verifies `viewer_confirm` and replies with the corresponding host confirmation.
The viewer then sends an encrypted `RequestAccess { name, passwordProof? }`. The host
renames the session at contact time, before the viewer types anything: it displays the
viewer name/IP and a 6-digit code derived from the session key, while the viewer shows
the password field. A saved password is included in the first request and authorizes it
immediately. A password typed while the prompt is open is sent as an encrypted
`PasswordProof` on the same stream. On Accept (or a valid proof), the host sends
`AccessDecision { accepted: true }`; on Deny or a 60-second timeout it sends
`accepted: false` and closes. The host approval or the password proof is the
authorization boundary. The verification code lets both users detect a key-exchange
man-in-the-middle.

#### Password fallback (0)

```text
key   = PBKDF2-HMAC-SHA256(password, salt, 120000 rounds, 32 bytes)
proof = HMAC-SHA256(key, "rottmandesk-password-v1" || host_public)
```

The viewer sends the 32-byte proof. The host verifies it in constant time with
`hmac::Mac::verify_slice`. A failed proof closes the connection after a short delay. The
password is never sent. This mode is kept for unattended access and saved passwords.

### Record framing

After the handshake, every message is an encrypted record:

```text
u32 BE total_length        // includes kind + nonce + ciphertext
u8     kind                // 1 = JSON control, 2 = JPEG frame
[12]   nonce               // random per record
[..]   AES-256-GCM ciphertext + tag
```

`kind` is used as associated data, so flipping the kind invalidates the tag. A record's
plaintext is limited to 32 MiB. A frame record is either a complete JPEG or, when the
viewer sends `partial: true` in `Start`, an 18-byte big-endian header followed by JPEG
data: `magic "RDF1" | flags | x, y, w, h, screen_w, screen_h`. The header is
self-describing, so a viewer can still parse full frames from a host that declines
partial updates. Multi-crop frames carry a crop count and one `x, y, w, h, length`
record per JPEG. Sessions without partial support carry raw JPEG records.

Hardware video uses `kind = 3` (`KIND_VIDEO`). The payload is a 16-byte header
(`magic "RDV1" | flags | pts_ms | width | height`) followed by an Annex B H.264 access
unit. The viewer configures WebCodecs from the preceding `VideoMode` message and falls
back to JPEG if `VideoDecoder` is unavailable.

## Host pipeline

1. `host::run` binds the listener and starts the UDP announcement task.
2. One active session is allowed. Additional TCP connections are closed immediately.
3. After the public intro is written, an early close or timeout (a viewer contact
   preflight) is treated as benign and produces no host error toast. A wrong password
   proof or failed key confirmation is still rejected and reported.
4. Approval mode emits a `connection-request` event and waits up to 60 seconds for
   `respond_connection_request` (Accept/Deny). The pending request is stored in app state.
5. `Hello` → wait for `Start` with a 12-second timeout.
6. `capture::CaptureSession` picks a backend: DXGI Desktop Duplication on the installed
   service's normal desktop, Windows Graphics Capture in the portable host, and GDI for
   Winlogon/UAC and view-only sessions.
7. The capture loop:
   - reads the current `LiveSettings` atomics (fps, JPEG quality, max width, partial, video),
   - throttles to the requested frame interval,
   - copies the BGRA desktop image once per presented frame,
   - seeds the viewer with one GDI frame so an idle desktop is visible before DXGI
     delivers its first change,
   - for DXGI, collects dirty and moved rectangles, marks a 64 px grid, and merges runs
     into up to 12 crops; the first frame, preset/resolution changes, coverage above 60%,
     and a 5-second refresh use a full frame,
   - when video is requested and a hardware encoder exists, creates a Media Foundation
     H.264 MFT, pumps its async events, converts BGRA→NV12, and sends `KIND_VIDEO` access
     units at the native display size; an idle desktop gets one duplicate input to flush
     the encoder's one-frame delay,
   - feeds the encoder a wall-clock sample timestamp instead of a fixed 30 fps grid, so
     the rate controller gets a full second's bit budget when the desktop only changes a
     few times per second,
   - configures peak-constrained VBR, a 300-frame GOP, and no B-pictures through
     `ICodecAPI`, so periodic IDRs get a real bit budget instead of the MFT's hidden
     quality default,
   - forces an IDR when more than half the screen changed at once (window switch or large
     scroll), because a P-frame cannot represent a scene change without smearing text,
   - resizes with `fast_image_resize` when the JPEG frame exceeds the width cap,
   - encodes JPEG with `jpeg-encoder`,
   - pushes into a small `sync_channel` (capacity 8 with H.264, 1 otherwise); the JPEG
     path keeps only the newest frame so latency cannot build up behind a slow link,
   - with H.264, a refused frame marks a lost reference: the encoder is forced to a
     keyframe and deltas are held back until it arrives, so the viewer never displays a
     delta whose reference went missing. A viewer keyframe request or a scene-change IDR
     does not discard deltas, because the reference chain is still intact,
    - keeps the console display awake while a viewer is attached, because a display that
      powers down stops DXGI from presenting frames and freezes the remote image,
    - watches the duplication: after two seconds without a presented frame it compares a
      GDI snapshot with the last captured image. If the desktop changed, the capture
      thread ends and the supervisor reopens DXGI with an exponential backoff while GDI
      covers the gap. A panic in the capture thread is caught the same way instead of
      leaving the backend marked alive forever,
    - rebuilds the H.264 encoder when the desktop is presenting but no access unit came
      out for five seconds (a driver reset can silently stall a hardware MFT).
8. A forwarding thread moves frames into a Tokio channel consumed by the session writer.
   H.264 frames are forwarded with backpressure (`blocking_send`) because dropping one
   would corrupt every delta until the next keyframe; JPEG frames are still dropped when
   the writer is busy. Every H.264 frame carries an encoder generation so a viewer can
   discard frames left over from the stream that ran before a codec switch.
9. The writer encrypts JSON and frames and writes them to the TCP socket. A control
   channel is prioritized over frames, and partial-negotiated frames carry the crop header.
10. Once per second the host emits `Stats` (frames sent, kbps, output dimensions, input
    state) and updates its Tauri UI status.
11. Incoming JSON events update the live settings or drive `InputState` (mouse/keyboard).
    Input injection is gated by the host's `allow_input` atomic. A `Clipboard` message
    replaces the remote clipboard with the viewer's text; a 700 ms host timer sends the
    remote clipboard back to the viewer. Only plain text up to 512 KB is synced, and the
    exchange is skipped while the secure desktop is attached.
12. On disconnect/stop, keys and mouse buttons are released, capture is stopped, and the
    host returns to listening (unless the host was stopped entirely).

### Capture settings

| Preset | FPS | JPEG quality | Max width |
| --- | --- | --- | --- |
| Speed | 30 | 52 | 1600 |
| Balanced | 30 | 62 | 1600 |
| Quality | 30 | 80 | 1920 |

The viewer can switch presets during a session; the host applies the new values without
restarting capture. The viewer's **Adaptive** option picks one of the three from the local
frame pipeline (dropped frames, decode time, and the host's measured frame rate) and
re-sends the preset only when it changes. Once it has stepped down because the host could
not sustain a rung, it does not climb back to that rung for the rest of the session.

With hardware H.264, the encoder is created at the **native display size** and the
session's starting bitrate (8/12/18 Mbps). The desktop is not resized for video: the
`fast_image_resize` path used by JPEG crops produced horizontally tiled frames on the
NVIDIA host, so the capture buffer goes to the encoder directly. The quality menu is
disabled while H.264 is active and Adaptive does not retune the live video stream.
A host without a hardware encoder MFT keeps the JPEG crop path and all preset behavior.

The installed service agent captures the normal desktop with DXGI Desktop Duplication
(GPU) and switches to GDI for Winlogon/UAC and view-only sessions, where the pointer must
stay in the frame. It publishes the pointer shape and, when the viewer supports it, leaves
the pointer out of the bitmap so the viewer can draw it with the local mouse at display
refresh rate. The portable host uses Windows Graphics Capture and keeps the pointer in the
frame.

DXGI and Windows Graphics Capture are change-driven. An idle desktop can report low
FPS/bitrate; motion produces new frames at up to the configured rate. This is expected
behavior.

## Viewer pipeline

1. `commands::contact_peer` resolves the target. For a direct address it opens TCP, reads
   and validates the public intro, then returns hostname/address metadata and
   disconnects. For a relay target it asks `/presence` instead, because the intro only
   exists after the relayed session starts. This command never receives a password.
2. `commands::connect_peer` connects to the confirmed address and performs the approval
   handshake, attaching an optional password proof from the same screen. It emits
   `approval-waiting` with the verification code, sends `RequestAccess`, and waits up to
   70 seconds for `AccessDecision`. The request starts immediately after contact, so the
   host prompt and the viewer's password field are live at the same time. A password
   typed during the wait is sent on the same stream as `PasswordProof`.
   It then reads `Hello`, binds an ephemeral loopback TCP listener, and returns a viewer
   id plus a `ws://127.0.0.1:<port>/?token=...` URL and peer metadata. Established viewer
   sessions live in a registry keyed by that id, one entry per tab.
3. `client::run` accepts exactly one WebSocket connection. The request is rejected unless
   its query token matches the random 24-byte hex token.
4. It sends `Hello` JSON to the webview and `Start` to the host.
5. The main loop multiplexes:
   - TCP records from the host (frames → WS binary; stats/pong/input state → WS JSON),
   - WebSocket text events (pointer/keyboard/quality → encrypted TCP records),
   - a 2-second ping timer.
6. Frames are forwarded through a bounded channel. Full frames reset the canvas; dirty
   crops are queued (up to 24) and painted at the scaled crop coordinates instead of
   replacing the whole image. In full-frame mode the webview keeps only the latest pending
   frame while decoding, so a slow UI drops work instead of growing latency.
7. When the host sends `VideoMode { enabled: true }`, the webview creates a WebCodecs
   `VideoDecoder`, copies each decoded `VideoFrame` into a CPU RGBA buffer with
   `frame.copyTo`, and writes it with `putImageData` to a software-backed canvas
   (`willReadFrequently`). Decoded frames are drawn in order through a render chain.
   Access units are decoded strictly in arrival order; the asynchronous Blob reads are
   serialized so a large keyframe cannot be fed after a later P-frame. A bridge drop sends
   `video_gap`, and the webview discards deltas until the next keyframe instead of
   painting a corrupted one. Codec selection is automatic: the viewer asks for H.264 only
   when WebCodecs exists, the host keeps JPEG when it has no hardware encoder, and a
   decoder error sends `Start` with `video: false` so the host returns to JPEG crops.
   Decoder starts, decoder errors, and keyframe gaps are reported with `ViewerLog` to the
   host log. The host's periodic line reports encoded frames/keys/IDRs, the largest access
   unit, NAL and slice counts, refused inputs, and held deltas.
7. On exit, the backend sends a close message, emits `viewer-closed` with its viewer id,
   cancels the session, and removes only that entry from the viewer registry. Other tabs
   keep their connections. Only one approval handshake may be in flight at a time because
   the pending-password channel is shared.

### File transfer

The viewer's **Files** button (and the sidebar's File Transfer entry) opens a panel that
lists a remote directory and supports upload, download, recursive folder upload, new
folder, delete, pause/resume, and large-transfer progress. Messages travel over the
already authenticated and encrypted session:

- `FileList` returns a path, the default home (`C:\Users` on Windows), and entries with
  name, path, directory flag, size, and modified time.
- `FileStart`/`FileChunk`/`FileDone` stream a download in 256 KiB base64 JSON chunks; the
  webview chooses a native Save As path with `rfd` and writes through a persistent local
  `BufWriter` (`begin_file_download`, `append_file_download`, `finish_file_download`,
  `abort_file_download`) so large files are not reopened per chunk.
- A viewer that sets `file_v2` in `Start` gets a bounded window of download chunks (16 in
  flight) and acknowledges each written chunk with `FileAck`. `FileTransferPause` pauses
  or resumes the host-side download task, and `FileTransferCancel` stops it and removes
  partial files. Old viewers omit `file_v2` and receive the legacy unthrottled stream; old
  hosts ignore the new commands.
- `FileUploadStart`/`FileChunk`/`FileUploadDone` stream an upload in 256 KiB chunks. The
  host creates missing parent directories, appends each decoded chunk, flushes on
  completion, and deletes partial files on cancel or write failure. Existing files are
  replaced. Upload pause is handled in the viewer while the transfer task waits, and the
  viewer applies WebSocket `bufferedAmount` backpressure so large uploads do not build an
  unbounded send queue.
- **Drag-and-drop:** files and folders dropped from the OS onto the active viewer are
  uploaded to the current remote folder (the panel opens and resolves the remote home if
  needed). Native paths are read in chunks with `read_local_file_chunk` and local folders
  are walked with `local_file_info` / `list_local_directory`. Remote file rows can be
  dragged to the panel's download strip to start a download.
- `FileMkdir`, `FileDelete`, and `FileRename` return `FileOpDone`; the panel refreshes
  after a successful operation. Progress updates are throttled to about 120 ms with
  smoothed speed and ETA for large transfers.

File operations run in the host session process with that session's filesystem access.
The panel never sends file paths as local viewer paths: downloads are written by the
viewer app, uploads are read from the browser's file picker or the paths supplied by
Tauri's native drag-drop event.

### Coordinate mapping

The webview computes normalized coordinates from the rendered `<canvas>` rectangle:

```text
x = clamp((clientX - rect.left) / rect.width, 0, 1)
y = clamp((clientY - rect.top) / rect.height, 0, 1)
```

The host maps those to the selected monitor and then to the Windows virtual desktop:

```text
px = monitor.x + x * (monitor.width - 1)
py = monitor.y + y * (monitor.height - 1)
dx = round((px - virtualX) * 65535 / (virtualWidth - 1))
dy = round((py - virtualY) * 65535 / (virtualHeight - 1))
```

`SendInput` uses `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` for multi-monitor and
negative-origin layouts. Buttons are posted after the move. Wheel deltas are inverted for
Windows' wheel direction and clamped.

### Keyboard mapping

- Modifier keys, function keys, arrows, navigation keys, and numpad keys map to Windows
  virtual-key codes via `event.code`.
- Printable characters without Ctrl/Alt/Meta are sent as `KEYEVENTF_UNICODE`, which keeps
  text input consistent between the viewer's and host's keyboard layouts.
- Ctrl/Alt/Meta combinations use virtual keys so shortcuts work.
- Pressed keys and buttons are tracked and released on blur, session end, input-disable,
  or viewer unmount to avoid sticky input.
- Dead keys, IME composition, and Ctrl+Alt+Delete through normal key events are not
  supported. Ctrl+Alt+Del uses the secure attention sequence instead (see below).

### Remote sign-in

The viewer can type a Windows account and password into the remote sign-in or lock
screen. This uses the existing encrypted record channel; no new transport is involved.

- The viewer offers the **Sign in** panel whenever remote input is enabled. The host's
  `Hello` advertises `secureLogin`, which tells the viewer whether the host can follow the
  Winlogon and UAC secure desktops. That is true only for the service agent
  (`desktop_following`); on a portable host the panel warns that it can only type into the
  current desktop.
- The panel sends `Login { username, password, submit, sas, dismissLock }`. The host types
  the account (if any), Tab, the password, and Enter, using `KEYEVENTF_UNICODE` key events.
  An empty account skips the account field and Tab, for screens that only show a password
  prompt. `TypeText` sends arbitrary text for other fields.
- The lock screen is a curtain: keystrokes sent before it is dismissed are lost. When the
  input worker is attached to the Winlogon desktop and `dismissLock` is set, the host first
  performs a mouse swipe up, waits for the sign-in screen, focuses the password field, and
  clears any stale text before typing. If the requested account matches the active console
  user, the host skips the account step and types only the password; otherwise it clicks
  **Other user** before typing the account, Tab, and password. SAS requests skip the swipe
  because the secure attention sequence reveals the sign-in screen. The viewer exposes this
  as **Swipe up the lock screen first** (on by default) and routes **Password only** through
  `Login` so it submits the password and presses Enter.
- The host reports the live secure-desktop state (`secure`) in `Stats`; the viewer closes the
  sign-in panel automatically when the host leaves Winlogon after a successful unlock.
- `SendSas` generates Ctrl+Alt+Del with `SendSAS(FALSE)` from `sas.dll`. The service agent
  runs as SYSTEM, so the services-only `SoftwareSASGeneration` policy (1) is enough. The
  host advertises `sas` only when that policy is enabled. `Login` can request SAS first
  and waits 900 ms for the desktop switch before typing. The toolbar **Ctrl+Alt+Del** button
  sends the same SAS immediately; the panel’s **Press Ctrl+Alt+Del first** checkbox only
  does it as part of the sign-in sequence.
- All three commands are gated by the host's `allow_input`. The host logs that a viewer
  typed text or requested sign-in, but never logs the account or password.
- The viewer stores Windows sign-ins in `%APPDATA%\com.rdesk.desktop\login_credentials.json`,
  keyed by host ID. The account and password are serialized together and encrypted with
  Windows DPAPI (current-user scope); the file contains only the host ID and ciphertext.
  This store is separate from `saved_devices.json`, so the rDesk host password and the
  Windows sign-in are saved independently. Credentials are sent only after the operator
  presses a panel button. Settings lists the saved host IDs (metadata only, without
  decrypting anything) and can forget them.
- The sign-in screen layout varies. If the machine shows a user tile with only a password
  field, use **Password only**; it dismisses the lock screen, types the password, and presses
  Enter. If it shows an account field, **Sign in** fills both. The portable host cannot reach
  the secure desktop, so there the panel only types into the focused field on the current
  desktop.

## LAN discovery

Host announcement (every 1.4 s, UDP to `255.255.255.255` and `127.0.0.1` on the discovery
port):

```json
{
  "magic": "ROTTMANDESK_DISCOVERY_V1",
  "version": 1,
  "id": "123456789",
  "hostname": "DESKTOP-ABC",
  "port": 47100
}
```

The viewer binds UDP `47101`, waits up to the requested timeout (0.5–5 s), validates the
packet, deduplicates by ID, excludes its own ID, and returns sorted peers. The source IP
is used as the peer address. No authentication is attached to announcements; the TCP
host approval decision or the password proof is the trust boundary.

## Local WebSocket bridge

Tauri events are JSON and are not a good fit for 20 frames/sec. Instead, the backend
serves a single binary WebSocket on `127.0.0.1`:

- path: `/?token=<random 24-byte hex>`
- only one accepted connection
- binary messages: JPEG frames
- text messages: `stats`, `latency`, `input_state`, `hello`, `error`, `closed`
- incoming text JSON: `pointer`, `button`, `wheel`, `key`, `start`

The `connect-src` CSP allows only `ws://127.0.0.1:*` (plus the Vite dev origin).

## Configuration and state

- `%APPDATA%\com.rdesk.desktop\config.json` stores ID, host password, hidden master
  password, ports, monitor index, auto-start, relay URL/secret, and default viewer
  preset.
- `%APPDATA%\com.rdesk.desktop\saved_devices.json` stores remote machine labels,
  targets, and **DPAPI-encrypted** viewer passwords, keyed by the host's 9-digit ID. The
  host includes its ID in the encrypted `Hello` message so saved credentials follow the
  machine even when the viewer connects by IP address.
- `%APPDATA%\com.rdesk.desktop\login_credentials.json` stores **DPAPI-encrypted** Windows
  sign-ins (account and password in one ciphertext), keyed by the same host ID. This is
  separate from the rDesk password store and is only read when the viewer opens the
  sign-in panel.
- Saving is user-initiated: the viewer prompts only after authentication succeeds and the
  first decoded frame arrives (`onReady` from the viewer), never from the pre-connect
  form. Declining writes nothing and suppresses the prompt for that host for the current
  app session.
- The ID is 9 digits, random, and persisted. It is not derived from hardware identifiers.
- On startup, `auto_start` controls whether the host begins listening automatically.
- Starting the host sets `auto_start=true`; stopping it sets `auto_start=false`.
- Password/port/display changes are locked while hosting so the active listener and
  credential set do not change under a connected viewer.
- The app is a normal per-user interactive process; it does not install a Windows service.

## Error handling and lifecycle

- Bind errors are reported to the UI with the failing port.
- A capture backend failure is reported and the session closes cleanly; DXGI falls back to
  GDI for secure desktops and view-only sessions.
- A DXGI duplication that stops presenting while the desktop changes is detected by a GDI
  watchdog and reopened with a backoff (GDI covers the gap). A display that would power
  down is kept awake for the duration of a session.
- A hardware H.264 encoder that stops producing access units while the desktop presents is
  rebuilt, and the viewer receives a new encoder generation.
- The viewer pings the host every two seconds. Once a host has answered a ping, fifteen
  seconds of silence ends the session and the app reconnects automatically, so a
  half-open TCP connection cannot leave a frozen image on screen. The host applies the
  same rule once the viewer has sent a ping.
- A slow viewer fills the bounded frame channel; capture drops frames instead of blocking
  the desktop.
- `stop_host` cancels the listener and active session, waits briefly for the port to be
  released, and persists auto-start off.
- The viewer's loopback bridge has a 25-second accept timeout. If the UI never opens the
  WebSocket, the session is torn down and the viewer is notified.
- On app exit, the process termination closes sockets and capture; no persistence or
  service remains.

## Performance notes

Measured on the development machines (Windows 11, 1920×1080 host):

- DXGI Desktop Duplication capture: ~1.5–2.5 ms per presented frame (versus ~20 ms for GDI
  `BitBlt` readback).
- Full-frame JPEG at 1600×900, quality 62: ~20–23 ms. Speed (1280 wide, quality 40) is
  roughly 9–12 ms.
- Dirty-region crops are typically well under 1 ms and a few KB; the host falls back to a
  full frame for the first frame, preset/resolution changes, coverage above 60%, and a
  5-second refresh.
- JPEG payload: ~70–140 KB for a full frame depending on content; crops are proportional
  to the changed area.
- Hardware H.264 (Media Foundation, 30 fps): ~1.8–3.3 ms per 720p frame and ~6.2 ms per
  1080p frame including BGRA→NV12 conversion. At 1600×900 the resize plus hardware encode
  is typically ~10–12 ms. Idle video sessions settle around a few hundred Kbps; motion
  stays near the session's starting bitrate (8/12/18 Mbps).
- CPU use is dominated by JPEG encoding when H.264 is unavailable; hardware H.264 moves the
  encode to the GPU. The current design prioritizes simplicity and compatibility over a
  fully adaptive video pipeline.

Future work: GPU-side scaling for preset resolution changes, a lower-bandwidth codec
(HEVC/AV1), and a fully adaptive bitrate controller.
