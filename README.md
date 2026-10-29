# rDesk

**A RustDesk-inspired remote desktop, rebuilt with Tauri 2, Rust, and React.**

![rDesk home screen](docs/screenshots/home.png)

![Host approval prompt with verification code](docs/screenshots/approval.png)

rDesk is an independent recreation of the RustDesk remote-control experience for
trusted Windows PCs, on a local network or through a relay you host yourself. It
captures a Windows desktop on the GPU with DXGI Desktop Duplication, streams JPEG crops
or hardware H.264 over an AES-256-GCM encrypted channel, and injects mouse and keyboard
input with Win32 `SendInput`.

This is a **working MVP**, not a drop-in RustDesk replacement. Internet sessions work
through the optional self-hosted relay (`relay/`), but there is no hosted service, NAT
traversal/hole punching, file transfer, audio, or clipboard sync.

## What works

- **9-digit device ID + host approval** with a RustDesk-style home screen.
- **Two-stage connection**: enter an ID/address and contact the machine first. No password
  is requested until the endpoint answers as an rDesk host.
- **No-password access**: the viewer requests access and the target machine shows an
  Accept/Deny prompt with a matching 6-digit verification code. The viewer is admitted
  only if the host accepts.
- **Optional password** for unattended access: after contact the host prompt opens
  immediately; a correct password (saved or typed) authorizes the same request without
  waiting for the host.
- **LAN discovery** over UDP broadcast; connect with an ID, or directly with `IP:port`.
- **Optional self-hosted relay** so the same 9-digit ID works over the internet behind
  NAT, with no inbound port or port forwarding. The relay only forwards ciphertext.
- **Direct-path preference** — hosts advertise their LAN and Tailscale addresses through the
  relay, and the viewer tries those before using the relay, which keeps RTT low when the
  machines can reach each other directly.
- **Live screen streaming** at up to 30 fps. The service host captures with DXGI Desktop
  Duplication and sends only the changed regions as cropped JPEG updates, which the viewer
  paints onto a persistent canvas. When the host has a hardware H.264 encoder, it offers a
  Media Foundation H.264 stream instead and the WebView2 viewer decodes it with WebCodecs.
  The pointer is drawn locally from the host's cursor shape so it never waits for a frame.
- **Automatic display fitting** — the viewer tells the host how much room the remote screen
  has, and the host switches the shared display to the closest supported resolution for the
  viewer's window (and back to the previous mode when the session ends).
- **Mouse and keyboard control** through Win32 `SendInput`.
- **Remote Windows sign-in** — the service host follows the lock and sign-in screens, swipes
  up the lock-screen curtain when needed, and the viewer can type a saved account and
  password into them, optionally pressing Ctrl+Alt+Del first. The credentials are encrypted
  with Windows DPAPI on the viewer and sent only on the explicit **Sign in** action. The
  panel closes automatically once the host leaves the secure desktop.
- **Host-controlled view-only mode** — turn remote input off without ending the session.
- **Hardware H.264** — on machines with an NVENC/AMF/Quick Sync Media Foundation encoder,
  the host streams H.264 at the preset width (1600 px for Speed/Balanced, 1920 for Quality)
  and the viewer decodes it in WebView2. Hosts without a hardware encoder (for example the
  QXL VM) and viewers without WebCodecs automatically stay on the JPEG crop path.
- **Adaptive / Speed / Balanced / Quality presets** — Adaptive starts from your default
  preset and steps between them as frames are dropped, decode is slow, or the host cannot
  keep up; the fixed presets update the live stream immediately.
- **Encrypted channel** using ephemeral X25519 + HKDF for approval (or PBKDF2 for the
  password fallback) and AES-256-GCM records, with a fresh salt/key per connection.
- **Session statistics** — FPS, bitrate, latency, remote resolution.
- **Recent sessions** and a nearby-device scanner.
- **Address book** — durable contacts with a label, 9-digit ID or IP address, notes, and
  search. Successful connections are added automatically; entries can be edited or removed.
  Passwords can optionally be saved with an entry.
- **Relay device list** — the Relay tab lists every host currently registered with your
  relay, including its name, version, and available/in-session state.
- **Remember passwords** for password-authenticated sessions: the connect form has a
  **Remember password** toggle, and the password is saved only after the host accepts.
  They are encrypted at rest with Windows DPAPI, keyed by the remote 9-digit ID, and can
  be managed or forgotten in Settings.
- **Local settings** for device ID, password, ports, display, auto-start, and input policy.
- **Session tabs** — keep several remote connections open and switch between them; background
  tabs stay connected without decoding frames.
- **Full-window viewer** with no toolbar chrome; close a session from its tab.

## What is intentionally missing

| Area | Status |
| --- | --- |
| NAT traversal / hole punching / P2P | Not implemented; a self-hosted relay covers the internet case |
| Hosted relay / accounts | Not implemented; you run your own relay with a shared secret |
| H.264/VP9/AV1 or hardware video encoding | Hardware H.264 via Media Foundation (NVENC/AMF/Quick Sync) with WebCodecs decode; JPEG crops remain the fallback. VP9/AV1 are not implemented |
| File transfer, clipboard sync, audio, chat | Not implemented |
| Terminal, port forwarding, camera view | Navigation placeholders only |
| UAC secure desktop and SendSAS validation | SendSAS is implemented and policy-gated; end-to-end UAC/SAS validation is still pending. The console agent covers pre-login and lock-screen sessions |
| Mobile / macOS / Linux host | Not implemented; Windows is the only validated host |
| RustDesk protocol compatibility | Not attempted; rDesk uses its own protocol |

## Requirements

- **Windows 10 1903+ or Windows 11** on the host machine (Windows 11 tested).
- WebView2 Runtime (included with current Windows 11; installable from Microsoft).
- For development: Node.js 20+ and a Rust MSVC toolchain with the Visual Studio C++
  build tools.

The viewer is the same Tauri app. It can be run on another Windows PC on the same LAN,
or anywhere with internet access when a relay is configured.

## Quick start

```powershell
npm install
npm run tauri dev
```

Tauri opens the desktop app. On the host:

1. Click **Start** under *This device* (or leave auto-start enabled after the first run).
2. Allow **rDesk** through Windows Firewall for **Private networks** if prompted.
3. Share the displayed 9-digit ID with the viewer. The password is optional: enter it on
   the viewer to connect without a prompt, or leave it blank and accept on the host.

On the other PC:

1. Open rDesk.
2. Enter the **9-digit ID**, or the host's direct address (`192.168.1.20:47100`), and
   click **Continue**. rDesk tries LAN discovery first, then the relay if one is
   configured, and verifies that the endpoint speaks the rDesk protocol.
3. The target immediately shows an Accept/Deny prompt with a matching verification code
   as soon as contact is made. You can accept there, or enter the host password in the
   viewer and click **Use password** to connect immediately.
4. A password saved from a previous session is sent with the request, so it connects
   without a prompt. A manually typed password is verified inside the live request.

### Over the internet

Run the relay (see [`relay/README.md`](relay/README.md)), then on **both** machines set
**Settings → Network → Relay server** to your relay URL (for example
`wss://relay.example.com`) and the same **relay secret** as the server's
`RELAY_SECRET`. Start hosting on the host; the This device card shows `Relay: connected`.
The viewer enters the 9-digit ID exactly as on a LAN. The relay is optional and off by
default.

The host makes only outbound connections to TCP 443, so no router port forward and no
Windows Firewall rule is needed for relay sessions. All session bytes — including the
handshake — stay inside the existing end-to-end encryption; the relay cannot read frames
or input.

Leave **Remember password** enabled in the connect form and rDesk saves this machine's
password once the host accepts the connection. Nothing is saved before authentication
succeeds. Saved passwords are encrypted with Windows DPAPI, keyed by the remote 9-digit ID,
and can be removed in **Settings → Saved machines**. Clicking a saved Recent/Nearby entry
fills the password automatically. Connections accepted without a password save nothing.

The host can stop accepting sessions with **Stop**, or disable remote input with the
**Allow remote input** switch.

### Ports

| Port | Protocol | Purpose |
| --- | --- | --- |
| `47100` | TCP | Encrypted screen + input stream (configurable) |
| `47101` | UDP | 9-digit ID discovery announcements (configurable) |
| `443` | TCP | Outbound only, to your relay for internet sessions |
| `8790` | TCP | Self-hosted relay WebSocket (server side, configurable via `RELAY_BIND`) |

If ID discovery is blocked by the network, direct `IP:port` works without UDP. The
relay port is only opened on the machine running the relay; put it behind a TLS proxy
when it is reachable from the internet.

### Building

```powershell
npm run build
npm run tauri build -- --no-bundle
```

The release executable is produced under your Cargo target directory
(`src-tauri/target/release/rdesk.exe` by default). A full NSIS installer can be
produced with `npm run tauri build -- --bundles nsis`.

This repository does not ship prebuilt binaries. Builds are unsigned, so Windows
SmartScreen may warn on first launch.

## How it works

```text
Host                                              Viewer
┌────────────────────────────┐                    ┌────────────────────────────┐
│ DXGI / WGC / GDI capture   │   AES-256-GCM      │ local WebSocket bridge     │
│  → full + dirty JPEG crops  │◄──────────────────►│  → persistent canvas       │
│  → encrypted TCP records   │   password proof   │  ← pointer/keyboard events │
│  ← input events            │                    │                            │
│  → Win32 SendInput         │                    │ React + Tauri UI           │
└────────────────────────────┘                    └────────────────────────────┘
             ▲                                                  
             │ UDP broadcast (ID, host, port)                   
             └──────────────────────────────────────────────────
```

- The host listens on TCP `47100`. The viewer reads an unauthenticated protocol intro and
  performs X25519 approval, optionally including a password proof inside the encrypted
  request. After the host accepts — or the proof verifies — it sends encrypted `Hello`,
  `Stats`, and JPEG frame records, and applies validated input events.
- The viewer authenticates, receives frames, and exposes them to the Tauri webview over
  a one-shot `127.0.0.1` WebSocket protected by a random token. This avoids high-frequency
  base64 IPC and keeps frame delivery binary.
- If a 9-digit ID is not found on the LAN and a relay is configured, the viewer asks the
  relay for that ID. The host keeps an outbound control connection to the relay; the
  relay pairs a fresh data tunnel to the viewer and splices bytes. The encrypted record
  stream inside the tunnel is unchanged.
- The viewer's React page draws frames to a `<canvas>` and maps pointer coordinates to
  the remote display. Keyboard events are captured only while the remote stage is focused.
- Screen capture uses DXGI Desktop Duplication on the installed service, Windows Graphics
  Capture in the portable host, and GDI for Winlogon/UAC and view-only sessions. Dirty
  rectangles become up to 12 coalesced crops per frame; full-screen changes and periodic
  refreshes still use a full JPEG. Frames are bounded by a small channel so a slow network
  drops frames instead of growing memory.

See [Architecture](docs/ARCHITECTURE.md) for protocol bytes and thread details.

## Security

- **Approval:** both sides perform ephemeral **X25519** key agreement, derive the record
  key with **HKDF-SHA256**, and exchange HMAC-SHA256 key confirmations. The host displays
  a 6-digit verification code derived from the session key; the viewer displays the same
  code. The host user accepts or denies the connection.
- **Relay:** an optional self-hosted relay forwards encrypted bytes between the two
  machines. It authenticates clients with a shared `RELAY_SECRET`, sees device IDs and
  traffic volumes, and cannot decrypt session content. The TLS connection to the relay
  protects that secret in transit; the rDesk encryption runs end to end inside it.
- **Password fallback:** both sides derive a 256-bit key from the password using
  **PBKDF2-HMAC-SHA256** (120,000 rounds, 16-byte random salt). The viewer proves
  knowledge of the password with an HMAC; the password itself is never transmitted.
- Before the password field or approval request is shown, the viewer performs an
  unauthenticated contact preflight: it connects, reads the host's public intro, validates
  the protocol, and disconnects. No password, proof, or key material is sent. Contact
  proves reachability and protocol compatibility, not host identity.
- Every record is encrypted and authenticated with **AES-256-GCM**, with a random nonce
  and the record kind as associated data.
- The local viewer WebSocket is bound to loopback and requires a per-session random token.
- The optional host password is stored in plaintext for the current Windows user under
  `%APPDATA%\com.rdesk.desktop\config.json` so the host can display it. Protect the
  account with BitLocker/ACLs and do not reuse a sensitive password.
- Passwords saved for remote machines are **not** stored in plaintext. `saved_devices.json`
  contains only Windows DPAPI ciphertext, scoped to the current Windows user. They can be
  removed from **Settings → Saved machines**.
- On first launch after the rDesk rename, existing settings and DPAPI-encrypted saved
  passwords are copied from `%APPDATA%\com.rottmandesk.desktop` (or the older
  `%APPDATA%\com.tauridesk.desktop`) to `%APPDATA%\com.rdesk.desktop`. The wire protocol is
  unchanged, so rDesk and earlier Rottman Desk builds can still connect to each other.
- Approval mode gives each session an ephemeral key. Anyone who can reach the port can
  *request* access, but the host must explicitly accept. Compare the 6-digit code on both
  screens if you want to detect a man-in-the-middle.
- There is **no cloud identity**. The approval decision and the optional password are the
  trust boundary. This is designed for trusted LANs and a relay you control.
- rDesk is for devices you own or are explicitly authorized to access. Do not use it
  to access other people's machines.

More detail: [Security notes](docs/SECURITY.md).

## REA workflow

This recreation was produced using the [REA (Reverse Engineer Anything)](https://github.com/morluto/rea)
workflow against an installed RustDesk 1.5.0+68 target, combined with the public
RustDesk source as a read-only UI reference. REA 6.7.0 was used for static inspection
and evidence capture:

```powershell
npx -y rea-agents@latest analyze "C:\Program Files\RustDesk" --format json
npx -y rea-agents@latest inspect-rust-binary "C:\Program Files\RustDesk\librustdesk.dll" --format json
npx -y rea-agents@latest inspect-pe-resources "C:\Program Files\RustDesk\RustDesk.exe" --format json
```

The evidence shows that the installed target is a Flutter desktop application (its
JavaScript assets are Flutter manifests/wakelock shims), which is why REA's JavaScript
analyzer returns no Electron IPC surface. The native library is a 64-bit PE without
Cargo auditable metadata. The recreation therefore uses the observed product behavior,
UI tokens, and public documentation rather than pretending to recover Dart source.

Full write-up, evidence IDs, observed design tokens, and the feature matrix:
[REA recreation spec](docs/REA-SPEC.md). Raw evidence is retained in `docs/evidence/`.

## Project layout

```text
src/                       React + TypeScript UI
  components/              Sidebar, logo, toasts, switches, dialogs
  pages/                   Home, Settings, Viewer
  lib/                     Tauri API wrappers, types, recent sessions, clipboard
src-tauri/
  src/commands.rs          Tauri commands and runtime lifecycle
  src/config.rs            Local config, ID/password generation
  src/state.rs             App state, host/viewer handles, event emitters
  src/engine/
    crypto.rs              X25519/HKDF approval, PBKDF2 fallback, AES-GCM records
    protocol.rs            Versioned control messages and capture settings
    discovery.rs           UDP LAN announcements and scanning
    capture.rs             Monitor enumeration, DXGI/WGC/GDI capture, dirty crops
    video.rs               Media Foundation H.264 encoder, NV12 conversion, event pump
    host.rs                Listener, session, capture pipeline, input handling
    client.rs              Viewer connections and the local WebSocket bridge
    input.rs               Win32 SendInput mouse/keyboard injection
docs/                      REA spec, architecture, security, testing, evidence
relay/                     optional self-hosted internet relay (separate crate)
```

## Tests

```powershell
cd src-tauri
cargo test --lib
cargo test --lib capture_smoke_frame -- --ignored --nocapture
cd ..\relay
cargo test
cd ..
npm run build
```

The last verified run had 19 passing app unit tests, 4 relay tests, 1 ignored
desktop-dependent capture test, a successful 1600×900 capture smoke test, and a successful
Vite production build. See [Testing](docs/TESTING.md) for the two-machine and relay
checklists.

## Publishing an update

Updates come from one folder on superheavy: `~/updates`. There is no manifest and no catalog
to write — the file name *is* the manifest. nginx serves the folder read-only at
`http://superheavy:8099`, and rDesk reads `~/updates/rdesk/` (and the shared root) as a JSON
directory listing, keeps the names that start with `rdesk-` and a dotted version, and compares
the highest one with the running build.

Bump every version field and publish in one go:

```powershell
npm run release patch
```

That is `scripts/release.ps1`, which updates `src-tauri/tauri.conf.json` (the About card shows it
at runtime), `package.json`, `package-lock.json`, `src-tauri/Cargo.toml` and the app's entry in
`src-tauri/Cargo.lock`, then builds and publishes through `scripts/publish-update.ps1`. Use
`minor`, `major`, or an explicit version such as `0.2.0`; add `-- -BumpOnly`, `-- -NoPublish`,
`-- -NoBuild`, or `-- -DryRun` as needed.

The publisher itself is `scripts/publish-update.ps1`, which:

1. runs `npm run tauri build` (NSIS bundle),
2. renames `src-tauri\target\release\bundle\nsis\rDesk_<version>_x64-setup.exe` to
   `rdesk-<version>.exe`,
3. writes `rdesk-<version>.exe.sha256` next to it, so downloads are checksum-checked,
4. copies both to `superheavy:~/updates/rdesk/`, checksum first, each landing with a `mv` so
   a client never sees a half-written installer.

Useful switches: `-NoBuild` to publish a setup.exe that is already built, `-DryRun` to build
and hash without uploading, `-SshHost` and `-RemoteRoot` to publish somewhere else. The script
refuses to upload when the bundle's file name does not carry the version in
`tauri.conf.json`, because publishing an old build under a new number would make every copy
offer the same update forever.

A copy running anything older opens the update prompt on its next launch and can also be
checked by hand from Settings → **Updates** → **Check for updates**. **Install now** downloads
the installer, verifies the sidecar hash when one is present, and starts it in silent update
mode (`/S /UPDATE /R`): the app quits, the NSIS installer replaces the old build without any
dialog, and the new build reopens when it is done. Old installers can be deleted whenever they
are no longer useful; clients ignore anything whose name does not parse. There is no signing
key: the folder is only reachable from the LAN and the tailnet, and downloads are checksummed
against the sidecar when it exists.

## Limitations and caveats

- **Internet sessions need a relay.** There is no hosted service, NAT traversal, or hole
  punching. Run the included relay (`relay/`); it adds one network RTT and its bandwidth
  is the practical cost limit. LAN sessions never touch it.
- **DXGI and Windows Graphics Capture only produce frames when the desktop changes**, so an
  idle screen may report low FPS/bitrate. That is expected and saves bandwidth.
- **Dirty-region updates are crops, not a video codec.** Large full-screen changes (video,
  games, a maximized terminal repainting) fall back to full JPEG frames unless hardware
  H.264 is active.
- **Hardware H.264 uses the preset width and the session's starting bitrate** (1600 px at
  8/12 Mbps for Speed/Balanced, 1920 px at 18 Mbps for Quality). The quality menu is
  disabled while H.264 is active; Adaptive does not retune the video stream. Machines
  without a hardware encoder (including the QXL VM) stay on JPEG crops.
- **H.264 decode runs in WebView2.** A current WebView2 runtime is required; the viewer
  automatically falls back to JPEG if `VideoDecoder` is unavailable or rejects the stream.
- **UAC secure desktop, the lock screen, and some protected content cannot be captured by
  the portable host.** The installed service agent (desktop-following DXGI/GDI) can capture
  them.
- **Ctrl+Alt+Delete and elevated windows** are not injectable from a normal-integrity
  process. The service agent can send Ctrl+Alt+Del with `SendSAS` when the machine policy
  allows it; otherwise run rDesk at the same integrity level as the apps you control.
- **Self-connect** (`127.0.0.1` on the same machine) works for diagnostics but creates a
  mirror and a pointer feedback loop. Use two machines for a real test.
- **JPEG is bandwidth-heavy** compared with H.264/VP9. Hardware H.264 is used when the host
  has an encoder; otherwise Balanced mode typically uses several Mbps to ~20 Mbps depending
  on motion and content.
- **Single viewer per host** in this MVP.
- The viewer quality menu changes the live capture path; the next session starts from the
  saved starting quality, and Adaptive adapts from there. Hardware H.264 keeps the session's
  starting quality for the life of the stream.

## License and attribution

rDesk is licensed under **AGPL-3.0-or-later**. It is an independent implementation
and is **not affiliated with, endorsed by, or a replacement for RustDesk**. RustDesk is a
product of Purslane Tech Pte. Ltd. No RustDesk source code is included in this project;
the public source was used only as a reference for observed UI measurements and
behavior. See [Third-party notices](THIRD_PARTY_NOTICES.md).
