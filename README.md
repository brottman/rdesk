# rDesk

**A RustDesk-inspired remote desktop built with Rust and egui.**

![rDesk home screen](docs/screenshots/home.png)

![Host approval prompt with verification code](docs/screenshots/approval.png)

![rDesk settings](docs/screenshots/settings.png)

rDesk is an independent recreation of the RustDesk remote-control experience for
trusted machines on a local network or through a relay you host yourself. It
captures a desktop with DXGI Desktop Duplication or Windows Graphics Capture on
Windows, or KWin ScreenShot2, GNOME Shell, wlroots (`grim`), or X11 on Linux,
streams JPEG frames/crops or hardware H.264 over an AES-256-GCM encrypted
channel, and injects mouse and keyboard input with Win32 `SendInput` on Windows
or a uinput virtual device on Linux.

This is a **working MVP**, not a drop-in RustDesk replacement. Internet sessions
work through the optional self-hosted relay (`relay/`), but there is no hosted
service, NAT traversal/hole punching, or audio/chat.

The desktop app is written in pure Rust with **eframe/egui 0.37** in
`crates/rdesk`; it talks directly to `rdesk-core` for hosting, viewing, LAN
discovery, relay transport, and the wire protocol. Run it with
`cargo run -p rdesk` during development or `nix build .#rdesk` on NixOS.

The viewer and host run on Windows and Linux (KDE Plasma, GNOME, wlroots, and
X11). Windows and Linux also have host service modes that can cover the
lock/sign-in screen and follow the active desktop session.

## What works

- **9-digit device ID + host approval** with a RustDesk-style home screen.
- **Two-stage connection**: enter an ID or address and contact the machine first.
  A connection tab opens with the device details and asks for a password or
  approval only after the endpoint answers as an rDesk host.
- **No-password access**: the viewer asks the target to accept, and the target
  machine shows Accept/Deny with a matching 6-digit verification code. The
  viewer is admitted only if the host accepts.
- **Optional host password / hidden master password** for unattended access:
  the user-facing host password shown on Home can be changed or regenerated
  independently, and a correct password (saved or typed) authorizes the
  connection without waiting for approval on the host. A separate hidden system
  master password is also accepted as an alternate password when configured.
- **LAN discovery** over UDP broadcast; connect with a 9-digit ID, or directly
  with `IP:port`. The Recent tab also scans the local network for nearby hosts.
- **Wake-on-LAN**: if a sleeping or unreachable local host does not answer, the
  viewer can send a magic packet to its MAC address (prefilled from the ARP table
  or remembered per host), then wait and continue the normal connection once the
  host wakes. Wake-on-LAN must be enabled in the host's BIOS and network adapter.
- **Optional self-hosted relay** so the same 9-digit ID works over the internet
  behind NAT, with no inbound port or port forwarding. The relay only forwards
  ciphertext.
- **Direct-path preference**: hosts advertise their LAN and Tailscale addresses
  through the relay, and the viewer tries those before using the relay, keeping
  RTT low when the machines can reach each other directly.
- **Live screen streaming** at up to 30 fps. Windows hosts capture with DXGI
  Desktop Duplication (Windows service) or Windows Graphics Capture (portable
  host) and send only changed regions as cropped JPEG updates, which the viewer
  paints into an egui texture. When the host has a hardware H.264 encoder, it
  offers a Media Foundation or FFmpeg H.264 stream instead and the viewer decodes
  it with bundled OpenH264. The Linux host captures through KWin ScreenShot2, GNOME
  Shell, wlroots `grim`, or X11 `XGetImage` and streams full-frame JPEG or
  hardware H.264 (NVENC, VAAPI, Quick Sync, or V4L2 M2M) when an encoder is
  available. With the installed Windows service the pointer is drawn locally from
  the host's cursor shape so it never waits for a frame and DXGI can leave it out
  of the capture; the portable Windows host and Linux capture include the pointer
  in the frame.
- **Viewer-side display selection**: when the host has multiple displays, the
  viewer's **Controls → Display** menu lists each monitor plus **All displays**, a
  single composite stream of the host's whole virtual desktop. Switching happens
  live without reconnecting or changing a host setting; the host's display
  setting is only the starting/default display. On multi-monitor hosts the
  remote-control view shows a monitor box for each display: with two monitors,
  click a box to switch to that monitor or turn the other on to view both; with
  three or more, each box selects one monitor and an All displays box captures
  the composite desktop. The viewer scales the stream
  locally to fit and remembers the display chosen for each host. **All displays**
  shows every monitor at the same time in its host layout; gaps or different
  display sizes appear as empty areas.
- **Mouse and keyboard control** through Win32 `SendInput` on Windows and uinput
  on Linux.
- **Clipboard sync**: plain-text clipboard contents follow the session in both
  directions during a full-control session, up to 512 KB.
- **Remote Windows sign-in**: the service host follows the lock and sign-in
  screens, moves the lock-screen curtain aside when needed, and the viewer can
  type a saved account and password into them, optionally pressing Ctrl+Alt+Del
  first. Credentials are encrypted with Windows DPAPI on the viewer and sent only
  on the explicit **Sign in** action. The panel closes automatically once the host
  leaves the secure desktop.
- **View-only mode**: the **View only (all sessions)** switch in the viewer's
  **Controls** menu suppresses mouse, keyboard, wheel, and clipboard input for
  every open session and for sessions opened later. In full control a floating
  indicator sits in the lower-right corner of the remote desktop; in view-only a
  full-width amber **VIEW ONLY MODE — input is not being sent to the remote host**
  warning bar spans the top of the remote view, an amber outline frames it, the
  window title changes to **rDesk — View Only**, and the surrounding UI chrome
  turns amber to make the mode unmistakable. The host always accepts
  primary-viewer control; secondary viewers on a multi-viewer host remain
  view-only.
- **Host connection window**: while a controlling remote session is active — a
  full-control screen session or sessionless CLI/files tools — the host desktop
  shows a small always-on-top **Remote control active** window with
  **Connected device: <hostname>** for the controlling viewer. View-only
  sessions are silent on the host: no banner appears
  when the primary viewer connects in view-only mode, switches to view-only, or
  when only secondary view-only viewers remain. The window ignores mouse clicks so
  it never blocks local work or remote input, hides when control ends, and stays
  visible even when the host rDesk window is minimized, hidden in the tray, or
  occluded. On Windows the installed service's session agent draws this banner
  itself, so it appears even when the rDesk UI is not running, and keeps
  reasserting its always-on-top window level while visible.
- **Remote host updates**: when remote update mode is active, Home shows the
  **Relay** tab with one-click **Update** controls over relay hosts running an
  older version than the latest GitHub-published release. Clicking **Update**
  talks directly to the host service without opening a screen session and asks
  it to install the newest release immediately; Windows hosts use the service
  updater or the direct installer flow and restart, while unsupported hosts
  report why they cannot self-update. **Update all** requests the update on every
  online machine running an older build. Host version checks compare against the
  latest published GitHub release, so a local unreleased build does not mark
  hosts on the current release as outdated.
- **Remote CLI**: right-click an open session tab or a device chip on Home and
  choose **Open CLI**. A full-control session opens PowerShell on Windows hosts
  or bash on Linux hosts in a terminal panel without leaving rDesk; closing the
  panel stops the shell. Opening from a device chip uses a sessionless tool
  connection with no screen capture or desktop session. The same tools
  connection also has a headless command-line frontend (`rdesk exec`, `rdesk
  cli`, and `rdesk get`) for troubleshooting over LAN or relay; see
  [Command-line remote tools](#command-line-remote-tools).
- **Sessionless files**: right-click an open session tab or a device chip and
  choose **Open files** to browse and transfer files without starting a desktop
  connection. CLI and file panels share the same encrypted tool connection.
- **Remote Windows Update**: right-click an open session tab or an online device
  chip on Home and choose **Install Windows updates**. The installed Windows
  service runs the Windows Update Agent as SYSTEM to scan, download, and install
  available software updates; it may restart the host when required. Hosts without
  the installed Windows service report why they cannot run it.
- **Remote machine restart**: right-click an open session tab or a device chip on
  Home and choose **Restart machine**. After confirming, the viewer authenticates
  directly with the host and asks it to reboot without opening a screen session;
  the request is refused when input is disabled for that session. Windows uses
  `shutdown.exe` and Linux uses systemd.
- **Hardware H.264**: machines with an NVENC/AMF/Quick Sync Media Foundation
  encoder (Windows) or FFmpeg hardware encoder (Linux) stream H.264 at the preset
  width (1600 px for Speed/Balanced, 1920 for Quality) and the viewer decodes it
  with bundled OpenH264. This includes the Windows **All displays** GDI
  composite. Hosts without a hardware encoder stay on the JPEG crop path.
- **Adaptive / Speed / Balanced / Quality presets**: Adaptive starts from your
  default preset and steps between them as frames are dropped, decode is slow, or
  the host cannot keep up; the fixed presets update the live stream immediately.
- **Encrypted channel** using ephemeral X25519 + HKDF for approval (or PBKDF2 for
  the password fallback) and AES-256-GCM records, with a fresh salt/key per
  connection.
- **Session statistics**: FPS, bitrate, latency, resolution, host version, and
  session ID in the viewer status bar.
- **Recent sessions** and a nearby-device scanner.
- **File transfer**: browse remote folders, drag local files or folders from the
  desktop onto the viewer to upload, drag a remote file row to the download strip
  to save it, and pause or resume active transfers. Large transfers stream in
  flow-controlled 256 KiB chunks with persistent local writers and throttled
  progress showing speed and ETA.
- **Address book**: durable contacts with a label, 9-digit ID or IP address,
  notes, saved passwords, and search. Successful connections are added
  automatically; entries can be edited or removed.
- **Relay device list**: the **Relay** tab lists every host currently registered
  with your relay, including its name, version, and available/in-session state.
- **Remember passwords**: the connect form has a **Remember password** toggle,
  and the password is saved only after the host accepts. They are encrypted at
  rest per remote host and can be managed or forgotten in **Settings → Saved
  machines**.
- **Local settings** for device ID, password, host/discovery ports, relay,
  default display, starting Adaptive quality, multiple viewers, auto-start,
  minimize-to-tray, and theme.
- **Automatic session resume**: the host issues a password-bound resume token in
  its greeting. If the connection drops (network blip or host restart), the
  viewer retries with backoff and reconnects without another approval or password
  prompt for up to 24 hours; changing the host password revokes outstanding
  tokens. The tab, view-only mode, display choice, and session ID are preserved
  across the reconnect.
- **Multiple viewers**: with **Allow multiple viewers** enabled (the default), up
  to four viewers can watch together, over both LAN/direct and relay connections.
  The first viewer has mouse/keyboard control; additional viewers join view-only.
  The host can turn the setting off to allow only one session.
- **Activity page**: routine connection, update, and settings messages collect in
  the sidebar **Activity** page with an unread badge instead of popping up over the
  app; only errors appear as temporary notifications.
- **Session tabs**: keep several remote connections open and switch between
  them; background tabs stay connected at a low 5 fps update rate without
  uploading textures until selected again. Middle-click a tab to close it. Right-click a tab or a Home device chip for **Open CLI**,
  **Open files**, **Copy device ID**, **Update host now**, **Forget saved
  password**, **Install Windows updates**, or **Restart machine**.
- **Full-window viewer** with a compact status bar, viewer **Controls** menu,
  fullscreen support, and no permanent toolbar chrome; close a session from its
  tab.

## What is intentionally missing

| Area | Status |
| --- | --- |
| NAT traversal / hole punching / P2P | Not implemented; a self-hosted relay covers the internet case |
| Hosted relay / accounts | Not implemented; you run your own relay with a shared secret |
| VP9 / AV1 video encoding | Not implemented; hardware H.264 is available on Windows and Linux, with JPEG as the fallback |
| Audio, chat, camera view, port forwarding | Not implemented |
| UAC secure desktop / SendSAS validation | The installed Windows service covers secure-desktop sign-in and sends Ctrl+Alt+Del with `SendSAS` when policy allows; end-to-end UAC/SAS validation is still pending |
| Other platforms | Not supported; Windows and Linux (KDE, GNOME, wlroots, X11) are the supported platforms |
| Linux dirty-region crops / display resizing | Not implemented; the Linux host sends full frames and the viewer scales locally. Wayland pre-login capture depends on the compositor exposing capture to the active greeter session |
| RustDesk protocol compatibility | Not attempted; rDesk uses its own protocol |

## Requirements

**Windows host**

- **Windows 10 1903+ or Windows 11** (Windows 11 tested).
- For development: a Rust MSVC toolchain with the Visual Studio C++ build tools;
  Node.js is only needed for the release/publishing wrapper scripts.

**Linux host**

- **KDE Plasma, GNOME, a wlroots compositor (Sway/Hyprland with `grim`), or X11.**
  KDE uses `org.kde.KWin.ScreenShot2`, GNOME uses `org.gnome.Shell.Screenshot`,
  wlroots uses `grim`, and X11 uses RandR/`XGetImage`.
- Display enumeration uses `kscreen-doctor`, `wlr-randr --json`, `xrandr`, or X11
  RandR.
- **Hardware H.264** is available when `ffmpeg` has NVENC, VAAPI, Quick Sync, or
  V4L2 M2M; otherwise the host falls back to full-frame JPEG.
- Read/write access to `/dev/uinput` for the user running rDesk (or the active
  session user for the system service). The NixOS module installs a `uaccess`
  udev rule; the Steam input rule on many systems already grants it.
- For the pre-login host service: `systemd-logind`, `loginctl`, and a
  root-writable `/var/lib/rdesk/config.json` or `RDESK_CONFIG` path.

**Viewer**

The viewer runs on Windows and Linux. It can connect on the same LAN, or
anywhere with internet access when a relay is configured.

## Quick start

```powershell
cargo run -p rdesk
```

rDesk opens the desktop app. On the host:

1. Click **Start** under *This device* (or leave **Start host on launch** enabled
   after the first run).
2. Allow **rDesk** through Windows Firewall for **Private networks** if prompted.
3. Share the displayed 9-digit ID with the viewer. The password is optional:
   enter it on the viewer to connect without an approval prompt, or leave it
   blank and accept on the host.

On the other PC:

1. Open rDesk.
2. Enter the **9-digit ID**, or the host's direct address (`192.168.1.20:47100`),
   and click **Connect**. rDesk opens a connection tab, tries LAN discovery first,
   then the relay if configured, and verifies that the endpoint speaks the rDesk
   protocol.
3. The target shows an Accept/Deny prompt with a matching verification code once
   contact is made. Accept there, or enter the host password in the connection
   tab and click **Connect with password** / **Use password** to connect
   immediately.
4. A saved password is used automatically when available. If **Remember
   password** is enabled, a newly accepted password is saved for next time.

### Linux (NixOS)

The flake builds the pure-Rust rDesk app and installs a desktop entry, icon, and an optional
NixOS module that grants `/dev/uinput` access:

```bash
nix build .#rdesk
./result/bin/rdesk

# Install for the current user (appears in the KDE launcher)
nix profile install .#rdesk

# Or from a flake-based NixOS configuration
programs.rdesk.enable = true;

# Optional: run the host as a systemd system service, including the
# display-manager greeter before login. Copy your config to /etc/rdesk/config.json
# (root-only) or set services.rdesk-host.configFile.
services.rdesk-host.enable = true;
```

For a plain `/etc/nixos/configuration.nix`, add the package to the user or system
profile and make sure the `uinput` udev rule and firewall ports are present:

```nix
services.udev.extraRules = ''
  KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"
'';
networking.firewall.allowedTCPPorts = [ 47100 ];
networking.firewall.allowedUDPPorts = [ 47101 ];
```

Start rDesk, click **Start** under *This device*, and share the 9-digit ID exactly
as on Windows. The Linux host captures the desktop and injects input through
uinput, so no portal permission dialog is needed after the udev rule is in place.
The relay, LAN discovery, encryption, approval prompt, address book, and session
tabs work the same way.

For pre-login access run `rdesk --linux-daemon` as a systemd service (or enable
`services.rdesk-host`), with the host config at `/etc/rdesk/config.json` or
`RDESK_CONFIG`. The daemon spawns a session helper as the user of the active
logind session (greeter before login, desktop after). Approval requests are denied
in Linux service mode because there is no GUI prompt, so connect with the saved
host password.

Linux host limitations: full-frame JPEG/H.264 only (no dirty-region crops), no
automatic display resizing, and Wayland pre-login capture depends on the greeter
compositor's capture API. Hardware H.264 requires `ffmpeg` with a supported
hardware encoder.

See [Linux notes](docs/LINUX.md) for the capture/input implementation,
permissions, and troubleshooting.

### Over the internet

Run the relay (see [`relay/README.md`](relay/README.md)), then on **both** machines
open the relay setup from **Relay → Set up** on Home or **Settings → Network**
and enter your relay URL (for example `wss://relay.example.com`) and the same
**relay secret** as the server's `RELAY_SECRET`. Start hosting on the host; the
This device card shows `Relay: connected`. The viewer enters the 9-digit ID
exactly as on a LAN. The relay is optional and off by default.

The host makes only outbound connections to TCP 443, so no router port forward and
no Windows Firewall rule is needed for relay sessions. All session bytes —
including the handshake — stay inside the existing end-to-end encryption; the
relay cannot read frames, input, or clipboard contents.

To hand out a build that already knows your relay, compile the URL and secret in:

```bash
RDESK_RELAY_URL='wss://relay.example.com' \
RDESK_RELAY_SECRET='<the relay server's RELAY_SECRET>' \
npm run publish -- -NoPublish
```

(On PowerShell, set `$env:RDESK_RELAY_URL` and `$env:RDESK_RELAY_SECRET` first.)

With Nix, pass them to the package instead:
`rdesk.override { relayUrl = "wss://relay.example.com"; relaySecret = "..."; }`.
The values seed **Settings → Network** on first launch and stay editable. They are
applied once per install, so clearing the relay in Settings is not undone on the
next start. Anyone who has the binary can extract the secret (with Nix it is also
visible in the derivation in the store), so treat it as a convenience default
that keeps the relay off scanners, not as a boundary against a determined user.

For a personal handout file, build with the relay (and optionally a master
password) compiled in and label the filename with a hash of the settings instead
of the values themselves:

```bash
RDESK_RELAY_URL='wss://relay.example.com' \
RDESK_RELAY_SECRET='<the relay server's RELAY_SECRET>' \
RDESK_MASTER_PASSWORD='<12-64 character master password>' \
npm run publish -- -NoPublish
```

The build carries the relay inside the binary (the service and the app fill it in
whenever no relay is saved yet, including a reinstall over an older config), and
the compiled master password becomes the hidden system master password, separate
from the user-facing host password shown on Home. Either password authenticates a
connection; the first-run master-password prompt is skipped. Rebuilding with a
different master password updates it on machines at the next service start, while
the user's own host password and a master password changed by hand survive
restarts. Such a build
is local-only: `scripts/release.mjs` refuses to publish a baked-relay/baked-password
build to GitHub. A convenient label is `rdesk-<version>-relay-<hash>.exe`, where
`<hash>` is a short SHA-256 of the relay URL and secret. The hash is only a label,
not a credential: the secret and master password are recoverable from the binary,
so treat the file like a password and keep it on your own machines.

Saved passwords are encrypted at rest and keyed by the remote host; on Windows
that means DPAPI for the current user, and on Linux AES-256-GCM with a random key
stored next to the records. Nothing is saved before authentication succeeds.
Saved passwords and Windows sign-ins can be removed in **Settings → Saved
machines**.

The host can stop accepting sessions with **Stop**. To stop sending input while
watching, use the viewer's **View only (all sessions)** switch.

### Ports

| Port | Protocol | Purpose |
| --- | --- | --- |
| `47100` | TCP | Encrypted screen, input, file, and CLI stream (configurable) |
| `47101` | UDP | 9-digit ID discovery announcements (configurable) |
| `443` | TCP | Outbound only, to your relay for internet sessions |
| `8790` | TCP | Self-hosted relay WebSocket (server side, configurable via `RELAY_BIND`) |

If ID discovery is blocked by the network, direct `IP:port` works without UDP. The
relay port is only opened on the machine running the relay; put it behind a TLS
proxy when it is reachable from the internet.

### Desktop app

rDesk is a pure-Rust eframe/egui desktop application in the root Cargo workspace:

```bash
npm run dev                       # cargo run -p rdesk
nix build .#rdesk                 # Linux package
./scripts/build-appimage.sh       # standalone AppImage at ~/rDesk.AppImage
```

`scripts/build-appimage.sh` builds through `nix build .#rdesk`, supports
`--skip-build` and `--out`, and copies the result to `~/rDesk.AppImage` (or over
SSH when `APPIMAGE_TARGET_HOST` is set). `npm run build:appimage` invokes it.

On Windows, `scripts/build-windows.ps1` builds the per-machine NSIS installer
with the `C:\Program Files\rDesk` location, `rdesk.exe` identity, shortcuts,
registry entries, service registration and `/S /UPDATE` update contract with no GUI relaunch. It
stages `rdesk-service.exe` and `rdesk-agent.exe` alongside `rdesk.exe`.
`npm run publish -- -NoPublish` uses this builder; publishing uploads the
`rdesk-<version>.exe` asset and sidecar. On first start rDesk reads the existing
`config.json` and `address_book.json` in the app config directory so upgrades
keep the host identity, relay, settings and bookmarks.

### Command-line remote tools

The `rdesk` binary can open the same authenticated sessionless tools connection
without the GUI. These commands run a command or shell on the host (`PowerShell`
on Windows, `bash` on Linux) or download a remote file, with no screen capture:

```bash
export RDESK_RELAY_URL='wss://relay.example.com'
export RDESK_RELAY_SECRET='<relay secret>'
export RDESK_PASSWORD_FILE="$HOME/.config/rdesk-host-password"  # or RDESK_PASSWORD / RDESK_MASTER_PASSWORD

rdesk exec relay:123456789 -- 'Get-Service sshd'
rdesk cli relay:123456789
rdesk get relay:123456789 C:/ProgramData/rDesk/logs/service.log ./service.log
```

- `exec` waits for the command to finish, streams its output, and exits with the
  remote command's status. Quote a remote command as one argument when it
  contains spaces or shell syntax. Use `--timeout SECONDS` to bound long runs
  (default 120 seconds for `exec`, 300 for `get`).
- `cli` provides an interactive line-oriented remote shell. Piped input is sent
  as commands and the remote shell is closed at EOF.
- `get` downloads one remote file to the current directory or an explicit local
  path (an existing directory receives the remote basename).
- Authentication uses `--password-file PATH`, `RDESK_PASSWORD_FILE`,
  `RDESK_PASSWORD`, or `RDESK_MASTER_PASSWORD`. With no password the normal host
  approval prompt is used and the verification code is printed to stderr.
  Hosts running the Windows service or headless Linux daemon deny approval
  prompts without an attached UI, so supply a host or master password there.
- The local rDesk config supplies the relay settings unless `RDESK_RELAY_URL`
  and `RDESK_RELAY_SECRET` are set. Prefix a 9-digit target with `relay:` to skip
  LAN discovery; direct addresses and LAN IDs also work.

### Building

On Windows:

```powershell
npm run dev
# or build the per-machine installer (target/release/bundle/nsis)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-windows.ps1
```

The installer is produced at
`target/release/bundle/nsis/rDesk_<version>_x64-setup.exe`. Release binaries
use `opt-level = 3`, thin LTO, one codegen unit, and stripped symbols.

On Linux:

```bash
nix build .#rdesk
# or build a standalone AppImage at ~/rDesk.AppImage
npm run build:appimage
# same script, with options for prebuilt output or a custom output path
./scripts/build-appimage.sh --skip-build --out /path/to/rDesk.AppImage
```

The Linux app needs the usual eframe/Wayland/X11 libraries (ALSA, xkbcommon,
libGL, X11/Xcursor/Xrandr/Xi, fontconfig, freetype, D-Bus) plus a Rust toolchain.
With Nix, `nix develop` provides the build environment and `nix build .#rdesk`
packages the app with its desktop entry, icons, and optional host daemon.

This repository does not ship prebuilt binaries. Windows release installers are
Authenticode-signed with the rDesk self-signed certificate
([`docs/rdesk-codesign.cer`](docs/rdesk-codesign.cer)); because that certificate is
not issued by a public CA, SmartScreen still warns until you explicitly trust the
certificate or replace it with a CA-issued code-signing certificate. Linux builds
are unsigned.

## How it works

```text
Host                                              Viewer
┌────────────────────────────┐                    ┌────────────────────────────┐
│ DXGI / WGC / GDI capture   │   AES-256-GCM      │ egui texture / painter     │
│  → full + dirty JPEG crops │◄──────────────────►│  ← pointer/keyboard events │
│  (Linux: ScreenShot2/grim) │   password proof   │                            │
│  → encrypted TCP records   │                    │ native egui UI             │
│  ← input events            │                    │                            │
│  → Win32 SendInput / uinput│                    │                            │
└────────────────────────────┘                    └────────────────────────────┘
             ▲
             │ UDP broadcast (ID, host, port)
             └──────────────────────────────────────────────────
```

- The host listens on TCP `47100`. The viewer reads an unauthenticated protocol
  intro and performs X25519 approval, optionally including a password proof
  inside the encrypted request. After the host accepts — or the proof verifies —
  it sends encrypted `Hello`, `Stats`, and JPEG/H.264 frames, and applies
  validated input events.
- **Sessionless tool connections** for **Open CLI** and **Open files** use the
  same authenticated handshake but mark the connection as tools-only: the host
  sends no capture frames and starts no desktop session, only file and shell
  messages over the encrypted channel.
- The viewer authenticates and receives frames and input acknowledgements
  directly in the native Rust runtime; the egui UI paints each frame into a
  texture and maps pointer/keyboard events to the remote desktop.
- If a 9-digit ID is not found on the LAN and a relay is configured, the viewer
  asks the relay for that ID. The host keeps an outbound control connection to
  the relay; the relay pairs a fresh data tunnel to the viewer and splices bytes.
  The encrypted record stream inside the tunnel is unchanged.
- The viewer maps pointer coordinates to the remote display and captures keyboard
  events while the remote stage is focused.
- Screen capture uses DXGI Desktop Duplication on the installed Windows service,
  Windows Graphics Capture in the portable Windows host, and GDI for
  Winlogon/UAC. Dirty rectangles become up to 12 coalesced crops per frame;
  full-screen changes and periodic refreshes still use a full JPEG. Frames are
  bounded by a small channel so a slow network drops frames instead of growing
  memory.
- The Linux host captures through KWin ScreenShot2, GNOME Shell screenshot,
  wlroots `grim`, or X11 `XGetImage`/RandR. It scales the frame to the preset
  width and encodes either full-frame JPEG or hardware H.264 through FFmpeg
  (NVENC/VAAPI/QSV/V4L2 M2M), falling back to JPEG when no encoder is usable.
  Pointer and keyboard events go to a pair of uinput virtual devices, so the same
  path works under Wayland and X11. Monitor geometry comes from `kscreen-doctor`,
  `wlr-randr`, `xrandr`, or RandR and is used to map normalized viewer coordinates
  onto the selected display or the combined layout for **All displays**.
- The Linux system service (`rdesk --linux-daemon`) watches `systemd-logind` for
  the active seat session and launches one helper as that session's user over an
  inherited socketpair. The helper inherits the greeter or desktop environment
  (Wayland/X11/D-Bus) and runs the normal host session; approvals are denied in
  service mode, so password authentication is required.
- The host advertises its display list to the viewer and re-enumerates it every
  few seconds and whenever the viewer requests a switch. If a monitor is added,
  removed, or rearranged, the updated list is sent to the viewer; if the active
  monitor disappears, the session falls back to the primary display
  automatically.
- Plain-text clipboard contents are exchanged inside the same encrypted records;
  input and clipboard messages are dropped when a session is view-only.

See [Architecture](docs/ARCHITECTURE.md) for protocol bytes and thread details.

## Security

- **Approval:** both sides perform ephemeral **X25519** key agreement, derive the
  record key with **HKDF-SHA256**, and exchange HMAC-SHA256 key confirmations.
  The host displays a 6-digit verification code derived from the session key; the
  viewer displays the same code. The host user accepts or denies the connection.
- **Relay:** an optional self-hosted relay forwards encrypted bytes between the
  two machines. It authenticates clients with a shared `RELAY_SECRET`, sees
  device IDs and traffic volumes, and cannot decrypt session content. The TLS
  connection to the relay protects that secret in transit; the rDesk encryption
  runs end to end inside it.
- **Password fallback:** both sides derive a 256-bit key from the password using
  **PBKDF2-HMAC-SHA256** (120,000 rounds, 16-byte random salt). The viewer proves
  knowledge of the password with an HMAC; the password itself is never
  transmitted.
- Before the password field or approval request is shown, the viewer performs an
  unauthenticated contact preflight: it connects, reads the host's public intro,
  validates the protocol, and disconnects. No password, proof, or key material is
  sent. Contact proves reachability and protocol compatibility, not host identity.
- Every record is encrypted and authenticated with **AES-256-GCM**, with a random
  nonce and the record kind as associated data.
- The optional host password is stored in plaintext for the current user under the
  app config directory (`%APPDATA%\com.rdesk.desktop\config.json` on Windows,
  `~/.config/com.rdesk.desktop/config.json` on Linux) so the host can display it.
  Protect the account with BitLocker/ACLs and do not reuse a sensitive password.
  The hidden system master password is stored in the same local config (in the
  Windows service it is machine-scoped DPAPI-encrypted like the host password).
- Passwords saved for remote machines are **not** stored in plaintext. On Windows,
  `saved_devices.json` contains only Windows DPAPI ciphertext, scoped to the current
  user. On Linux the records are encrypted with AES-256-GCM using a random key in
  `secrets.key` next to them (mode 0600). They can be removed from
  **Settings → Saved machines**.
- The wire protocol is versioned, so rDesk builds can still connect to compatible
  earlier rDesk hosts and viewers.
- Approval mode gives each session an ephemeral key. Anyone who can reach the port
  can *request* access, but the host must explicitly accept. Compare the 6-digit
  code on both screens if you want to detect a man-in-the-middle.
- There is **no cloud identity**. The approval decision and the optional password
  are the trust boundary. This is designed for trusted LANs and a relay you
  control.
- rDesk is for devices you own or are explicitly authorized to access. Do not use
  it to access other people's machines.

More detail: [Security notes](docs/SECURITY.md).

## Project layout

```text
Cargo.toml                 Root Cargo workspace
crates/
  rdesk/                   Native egui/eframe desktop app and UI
    src/app.rs             UI, viewer/controls, host card, dialogs, settings
    src/cli.rs             Headless exec/cli/get tools and file transfers
    src/frames.rs          Background JPEG decode worker for remote frames
    src/config.rs          Local config, address book, migration
    src/host.rs            In-process host lifecycle and status bridge
    src/service.rs         Windows service UI pipe (stub on other platforms)
    src/linux_service.rs   Linux systemd host daemon and per-session helper
    src/viewer.rs          Direct TCP/relay viewer runtime and frame decoding
    src/updates.rs         GitHub update check, download, and installer launch
    src/startup.rs         Single-instance startup and stale process cleanup
    src/tray.rs            Desktop tray menu and status
  rdesk-core/src/
    crypto.rs              X25519/HKDF approval, PBKDF2 fallback, AES-GCM records
    protocol.rs            Versioned control messages and capture settings
    discovery.rs           UDP LAN announcements and scanning
    relay.rs               Relay protocol and direct-path negotiation
    wol.rs                 Wake-on-LAN magic packets and local ARP lookup
    files.rs               Remote file listing and transfer helpers
    shell.rs               Remote PowerShell/bash session handling
    clipboard.rs           Plain-text clipboard exchange
    capture.rs             Windows monitor enumeration, DXGI/WGC/GDI capture
    capture_linux.rs       KWin/GNOME/grim/X11 capture and Linux monitors
    video.rs               Media Foundation H.264 encoder (Windows)
    video_linux.rs         FFmpeg hardware H.264 encoder pipe (Linux)
    host.rs                Sessions, capture pipeline, input/tools handling
    input.rs               Win32 SendInput and platform input workers
    input_linux.rs         uinput virtual mouse/keyboard
    ipc.rs                 Service/agent control protocol
    updates.rs             Release metadata and version comparison
  rdesk-service/           Windows host service
  rdesk-agent/             Windows console-session agent and host banner
  probe/                   Windows service/agent diagnostic probe
icons/                     App icons used by the packages and tray
nix/                       Nix package, desktop entry, and Linux host unit
flake.nix                  Nix package, dev shell, and NixOS module
docs/                      Architecture, security, service, Linux, and testing notes
relay/                     Optional self-hosted internet relay (separate crate)
scripts/                   AppImage, Windows installer, signing, and release tools
```

## Tests

On Windows:

```powershell
cargo test -p rdesk -p rdesk-core
cargo clippy -p rdesk -p rdesk-core --all-targets
cargo test --lib capture_smoke_frame -- --ignored --nocapture
cargo test --manifest-path relay/Cargo.toml
```

On Linux:

```bash
cargo test -p rdesk -p rdesk-core
cargo clippy -p rdesk -p rdesk-core --all-targets
cargo run -p rdesk-core --example linux_capture_session
nix build .#rdesk
```

The Linux capture example enumerates displays, captures one frame through the
detected compositor backend, and writes `/tmp/opencode/rdesk-linux-frame.jpg`. The
uinput path can be checked by starting the host and looking for `rDesk virtual
mouse` and `rDesk virtual keyboard` in `/proc/bus/input/devices`. The headless
service can be tested from a desktop terminal with
`./result/bin/rdesk --linux-daemon --config /tmp/rdesk-host.json`.

See [Testing](docs/TESTING.md) for the two-machine and relay checklists.

## Publishing an update

Updates are GitHub releases on `brottman/rdesk`. There is no manifest, catalog, or
server to maintain — the release *is* the update. Each release carries a
`rdesk-<version>.exe` asset, and rDesk asks the public releases API for the newest
non-draft, non-prerelease release whose asset matches that name and compares its
version with the running build.

Bump every version field with the code change, then publish the version already in
the tree:

```bash
npm run publish
```

On Windows that is `scripts/release.ps1 -NoBump`, which builds and publishes the
current version through `scripts/publish-update.ps1`. `npm run publish` takes no
version argument — bump `package.json`, the workspace version in `Cargo.toml`,
and the workspace crate entries in `Cargo.lock` yourself. Add `-- -NoPublish` or
`-- -DryRun` as needed; `-NoBuild` and `-Bridge` stay Windows-only.

Publishing needs a GitHub token with `contents: write` on the repository, in
`GITHUB_TOKEN` (or `GH_TOKEN`). The repository has to stay **public**: the check is
unauthenticated and the app ships no token. Windows installers are signed after
the build is copied back to Linux using `osslsigncode`; the signing certificate is
`RDESK_SIGN_PFX` with its password in `RDESK_SIGN_PASSWORD` (or the defaults
`~/projects/dotfiles/.secrets/rdesk-codesign.pfx` and the sibling `.pass` file),
with an optional `RDESK_SIGN_TIMESTAMP_URL` (default
`http://timestamp.digicert.com`).

On Linux the NSIS installer cannot be built locally, so `scripts/release.mjs`
copies the checkout to a separate build directory (`projects/<app>-build`) on the
starship build box over SSH, runs the same `release.ps1 -NoPublish -NoBump` there,
brings the installer back, and uploads the release from the local machine. The
separate directory keeps the starship git checkout clean. It needs key auth for
`brian@starship`; `RELEASE_BUILD_HOST`, `_USER`, `_HOME` and `_DIR` override the
build box, and `RELEASE_PUBLISH_REPO` the release repository. The build box keeps
its own `target` and Rust toolchain, so repeat builds are incremental; the build
is self-contained Rust + NSIS and needs no `npm ci`.

The publisher itself is `scripts/publish-update.ps1`, which:

1. runs `scripts/build-windows.ps1` (the pure-Rust NSIS bundle, using
   `scripts/installer.nsi`),
2. renames `target\release\bundle\nsis\rDesk_<version>_x64-setup.exe` to
   `rdesk-<version>.exe`,
3. writes `rdesk-<version>.exe.sha256` next to it, so downloads are
   checksum-checked,
4. creates the GitHub release `v<version>` (or reuses it when republishing that
   version) and uploads the installer plus its checksum. Same-named assets are
   replaced, so a retry never leaves two installers behind.

Useful switches: `-NoBuild` to publish a setup.exe that is already built, `-DryRun`
to build and hash without uploading, `-Repo` and `-Tag` to publish somewhere else,
and `-Draft` or `-Prerelease` (clients skip both). The script refuses to upload
when the bundle's file name does not carry the version in `package.json`,
because publishing an old build under a new number would make every copy offer the
same update forever.

A copy running anything older no longer checks or installs updates automatically.
Use the sidebar's **Check & install update** button or the tray's **Check for
updates** on the viewer. When remote update mode is active, the Relay tab on Home
shows an **Update** button over relay hosts on an older published build, plus an
**Update all** button for every online older host. Clicking a host's Update button
talks directly to its service without opening a session, asks it to install the
newest release immediately, and restarts it. If this app already has an open
screen session to that host, **Update** and **Update all** send the request over
that existing encrypted session instead of opening a second relay connection,
so connected/busy hosts update too. **Install now** downloads the installer, verifies
the SHA-256 GitHub reports for the asset (or the published sidecar), and starts
it in silent update mode (`/S /UPDATE`): the app quits, the NSIS installer
replaces the old build without any dialog, and updates never reopen the rDesk
GUI — host updates restart the Windows service/agent and desktop updates stay
closed until reopened. The installer ignores any old `/R` relaunch flag during
updates. The installer is Authenticode-signed with the rDesk
code-signing certificate; the public certificate is `docs/rdesk-codesign.cer`.
Trust that certificate in **Trusted Root Certification Authorities** and
**Trusted Publishers** if you want Windows to recognize rDesk as a trusted
publisher; replace it with a CA-issued certificate to remove the "unknown
publisher" warning without manual trust setup.

Linux builds are updated by rebuilding or upgrading the Nix package (for example
`nix profile upgrade rdesk` or `nixos-rebuild switch`); the `.exe` publisher is
Windows-only.

## Limitations and caveats

- **Internet sessions need a relay.** There is no hosted service, NAT traversal,
  or hole punching. Run the included relay (`relay/`); it adds one network RTT
  and its bandwidth is the practical cost limit. LAN sessions never touch it.
- **DXGI and Windows Graphics Capture only produce frames when the desktop
  changes**, so an idle screen may report low FPS/bitrate. That is expected and
  saves bandwidth.
- **Dirty-region updates are crops, not a video codec.** Large full-screen changes
  (video, games, a maximized terminal repainting) fall back to full JPEG frames
  unless hardware H.264 is active.
- **Hardware H.264 uses the preset width and the session's starting bitrate**
  (1600 px at 8/12 Mbps for Speed/Balanced, 1920 px at 18 Mbps for Quality). The
  quality menu is disabled while H.264 is active; Adaptive does not retune the
  video stream. Machines without a hardware encoder stay on JPEG crops.
- **H.264 decode:** the viewer bundles OpenH264 and decodes video access units
  on a dedicated bounded worker, keeping network reads and UI input responsive;
  if the decoder queue overflows it drops stale deltas and requests a fresh
  keyframe. If a host cannot encode H.264 the session stays on the JPEG crop
  path. If an advertised hardware H.264 stream does not produce a usable first
  frame, the viewer requests a keyframe and then switches the session back to
  JPEG automatically.
- **Texture updates and idle repaint:** dirty-region crops update only the
  changed texture rectangles (`TextureHandle::set_partial`) instead of
  rebuilding and uploading the whole canvas, and opaque captured frames use a
  direct premultiplied upload. Crops decoded in the same UI tick are batched
  into one set of merged texture updates, and replaced canvases/crop buffers
  are recycled through a bounded per-session RGBA buffer pool. Hidden tabs
  stream at 5 fps and skip GPU uploads until reselected; viewer/host events
  wake egui immediately, and the fast UI tick is reserved for spinners,
  reconnects, and first-frame waits instead of running continuously during an
  idle connected desktop.
- **Viewer telemetry:** the FPS tooltip shows host capture/encode time, viewer
  JPEG and H.264 decode time, UI prepare time, decoder queue drops, resyncs,
  and keyframe requests. A compact periodic line is printed to stderr while an
  active stream is running so software-decode cost can be measured before
  deciding on hardware decoding.
- **UAC secure desktop, the lock screen, and some protected content cannot be
  captured by the portable host.** The installed service agent (desktop-following
  DXGI/GDI) can capture them.
- **Ctrl+Alt+Delete and elevated windows** are not injectable from a
  normal-integrity process. The Windows service agent can send Ctrl+Alt+Del with
  `SendSAS` when the machine policy allows it; otherwise run rDesk at the same
  integrity level as the apps you control.
- **Linux capture backends cover KDE, GNOME, wlroots, and X11.** KDE uses KWin's
  ScreenShot2 D-Bus API, GNOME uses the Shell screenshot service (or X11 on GNOME
  X11), wlroots compositors use `grim`, and X11 uses RandR/`XGetImage`. Wayland
  pre-login capture still depends on the greeter compositor exposing its capture
  API.
- **All displays is a software composite.** On Windows it uses GDI BitBlt over the
  virtual desktop rather than DXGI/WGC, so it costs more CPU than a single-monitor
  DXGI stream. When the viewer supports it, the composite is encoded with
  hardware H.264 (capped to the preset width); otherwise unchanged frames are
  skipped and changed areas are sent as dirty-region JPEG crops. On Linux it
  captures each monitor and composites them into one full frame (hardware H.264 or
  JPEG).
- **The Linux host sends full frames.** There are no dirty-region crops or
  automatic display resizing. On a large display this costs more CPU and bandwidth
  than the Windows service host; hardware H.264 through FFmpeg is used when an
  encoder is available.
- **The Linux host needs `/dev/uinput` write access.** Without it the session
  still works view-only, but remote input is ignored. The NixOS module adds the
  `uaccess` rule.
- **The host connection window depends on the platform host process.** On Windows
  the installed service's console-session agent draws the native always-on-top
  click-through banner itself, so it appears even without the rDesk UI. On Linux
  the banner is owned by the rDesk UI process; a headless `rdesk --linux-daemon`
  host has no floating window even though the session is active. It is hidden for
  view-only sessions on both hosts.
- **The Linux host service is path- and permission-bound.** `rdesk --linux-daemon`
  needs systemd-logind for pre-login session discovery and spawns helpers as the
  active session user. Service-mode approval prompts are denied; use the host
  password. In-process hosting still stops when rDesk exits.
- **Self-connect** (`127.0.0.1` on the same machine) works for diagnostics but
  creates a mirror and a pointer feedback loop. Use two machines for a real test.
- **JPEG is bandwidth-heavy** compared with H.264/VP9. Hardware H.264 is used when
  the host has an encoder; otherwise Balanced mode typically uses several Mbps to
  ~20 Mbps depending on motion and content.
- **Up to four viewers per host** (three view-only secondaries). The first viewer
  keeps input; if that viewer leaves, existing secondary viewers stay view-only and
  the next new connection becomes interactive. More viewers require higher
  capture/JPEG bandwidth.
- The viewer quality menu changes the live capture path; the next session starts
  from the saved starting quality, and Adaptive adapts from there. Hardware H.264
  keeps the session's starting quality for the life of the stream.

## License and attribution

rDesk is proprietary software. All rights reserved. It is an independent
implementation and is **not affiliated with, endorsed by, or a replacement for
RustDesk**. RustDesk is a product of Purslane Tech Pte. Ltd. No RustDesk source
code is included in this project; the public source was used only as a reference
for observed UI measurements and behavior. See
[Third-party notices](THIRD_PARTY_NOTICES.md).
