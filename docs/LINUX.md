# Linux host and viewer

rDesk runs natively on Linux through the same Tauri app. The host supports several
desktop compositors, hardware H.264 through FFmpeg when available, and an optional
systemd service that can follow the display-manager greeter before login.

## What works

- **Viewer:** connect to any rDesk host (Windows or Linux), stream frames, inject input,
  use the address book, saved passwords, relay, LAN discovery, and session tabs.
- **Host:** share desktops on KDE Plasma, GNOME, wlroots compositors (Sway/Hyprland with
  `grim`), and X11 sessions. Input uses uinput virtual devices on both Wayland and X11.
- **Hardware H.264:** when `ffmpeg` has an NVENC, VAAPI, Quick Sync, or V4L2 M2M encoder,
  the host streams Annex B H.264 to the WebCodecs viewer and falls back to full-frame JPEG
  if the encoder is unavailable or fails.
- **Service / pre-login:** `rdesk --linux-daemon` runs as a systemd system service,
  watches logind for the active seat session (the greeter before login, the desktop
  after), and spawns one helper process as that session's user for each viewer.
- **Encryption and approval:** identical to Windows. Service-mode approval requests are
  denied because there is no interactive prompt; connect with the host password.

## What is Linux-specific

| Area | Implementation |
| --- | --- |
| Capture | KWin ScreenShot2 on KDE; GNOME Shell Screenshot on GNOME; `grim` on wlroots; RandR/`XGetImage` on X11 |
| Display enumeration | `kscreen-doctor -j`, `wlr-randr --json`, `xrandr --query`, X11 RandR, then a 1920×1080 fallback |
| H.264 | FFmpeg hardware encoder pipe (`h264_nvenc`, `h264_vaapi`, `h264_qsv`, or `h264_v4l2m2m`); JPEG fallback |
| Input | `/dev/uinput` virtual mouse and keyboard created by `evdev` |
| Clipboard | `arboard`, using the Wayland data-control protocol with an X11/XWayland fallback |
| Saved passwords | AES-256-GCM with a per-user `secrets.key` (mode 0600) in the app config directory |
| Display resizing | Not supported; the viewer scales the frame |
| Dirty-region frames | Not supported; the Linux host reports full frames |
| Service | `rdesk --linux-daemon` + `nix/linux/rdesk-host.service`; one helper per viewer as the active logind session user |

The Linux host reports full frames with the `partial` flag cleared, which the viewer
paints onto its persistent canvas exactly like a full Windows frame. Hardware H.264 is
advertised with the normal `VideoMode` message and uses the `Start.file_v2` / WebCodecs
path.

## Compositor backends

The backend is selected from the session environment (`XDG_CURRENT_DESKTOP`,
`XDG_SESSION_TYPE`, `WAYLAND_DISPLAY`, `DISPLAY`):

- **KDE:** `org.kde.KWin.ScreenShot2` (`CaptureScreen`/`CaptureActiveScreen`) into a
  memfd. Display geometry comes from `kscreen-doctor`.
- **GNOME:** `org.gnome.Shell.Screenshot.Screenshot` writes a PNG to a temporary file;
  `image`/`png` decodes it and crops to the selected monitor when needed. Display
  geometry uses `xrandr`/X11 when available, otherwise the full screen.
- **wlroots:** `grim -t ppm -` (or `-o <output>` for a selected display). Display
  geometry comes from `wlr-randr --json`. Install `grim` on Sway/Hyprland.
- **X11:** `XGetImage` on the root window with monitor geometry from `xrandr` or RandR
  `GetMonitors`; pure-software/remote X11 and Xfce/MATE/i3 sessions work without a
  compositor-specific screenshot service.

### Hardware H.264

`src-tauri/crates/rdesk-core/src/video_linux.rs` launches `ffmpeg` as an encoder pipe:

```text
raw BGRA frames on stdin -> h264_nvenc / h264_vaapi / h264_qsv / h264_v4l2m2m -> Annex B on stdout
```

The encoder is chosen from `ffmpeg -encoders` in the order NVENC, VAAPI, Quick Sync,
V4L2 M2M, and VAAPI is skipped if `/dev/dri/renderD128` is absent. Set
`RDESK_LINUX_H264_ENCODER` to override the selection (for example `h264_vaapi`). The
capture loop splits access units from the stream, marks IDR keyframes, and restarts the
encoder for a fresh keyframe when the viewer asks or after a dropped video frame.
NixOS packaging adds `ffmpeg` to the rdesk wrapper's `PATH`.

## Service / pre-login mode

Run the headless host daemon directly:

```bash
rdesk --linux-daemon --config /etc/rdesk/config.json
```

On NixOS enable it declaratively:

```nix
services.rdesk-host.enable = true;
# Or point at an explicit root-only config:
# services.rdesk-host.configFile = /etc/rdesk/config.json;
```

The packaged unit `nix/linux/rdesk-host.service` runs `rdesk --linux-daemon` as root and
sets `RDESK_CONFIG=/var/lib/rdesk/config.json` (`StateDirectory=rdesk`). On first start
the daemon creates a default root-only (0600) config with a generated host password and
the compiled hidden master password, if present; copy an existing user config to the
service path if you want the service to use the same device ID and passwords as the GUI.

Each accepted viewer connection:

1. Resolves the active graphical session via `loginctl show-seat seat0 -p ActiveSession`
   and `loginctl show-session <id>` (user, leader PID).
2. Reads the session environment from `/proc/<leader>/environ` (or scans the user's
   processes for `WAYLAND_DISPLAY`/`DISPLAY`) so the D-Bus, Wayland, X11, Xauthority, and
   runtime paths match the greeter or desktop.
3. Creates a socketpair, clears close-on-exec on the child descriptor, and launches the
   same binary as `rdesk --linux-session-agent <fd>` after `initgroups`/`setgid`/`setuid`
   to the session user.
4. Bridges the viewer stream (TCP or relay) to the helper. The helper runs the standard
   `rdesk_core::host::session` with the daemon's ID/password and the active session
   environment.

Because the helper runs as the session user, it sees that session's compositor and
window system; this is what makes pre-login (display-manager greeter) capture and X11
login screens possible. Service mode has no GUI approval prompt, so approval requests
are denied and the viewer must use the host password. Up to four viewers are handled
concurrently.

The service can also register with the configured relay. If started from a non-root
terminal (for local testing), the daemon uses its own environment and still spawns
helpers as the same user.

## Requirements

- A supported graphical session: KDE Plasma, GNOME, a wlroots compositor with `grim`, or
  X11.
- `kscreen-doctor`, `wlr-randr`, or `xrandr`/RandR for monitor geometry (optional; a
  synthetic display is used if all are absent).
- `ffmpeg` with a hardware H.264 encoder for H.264; otherwise JPEG is used.
- Read/write access to `/dev/uinput` for the user running rDesk (or the active session
  user in service mode).
- For service/pre-login mode: `systemd-logind`, `loginctl`, and root permission to launch
  helpers as the active session user.

### Permissions

The NixOS modules install:

```nix
services.udev.extraRules = ''
  KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"
'';
boot.kernelModules = [ "uinput" ];
```

Many systems already grant this through the Steam input rules. Check with:

```bash
getfacl /dev/uinput
# user:brian:rw- should be present
```

If the device is not writable, the session still connects and streams, but remote input
is ignored and the app logs `input injection is unavailable`.

If the NixOS firewall is enabled, allow the host stream and discovery ports:

```nix
networking.firewall.allowedTCPPorts = [ 47100 ];
networking.firewall.allowedUDPPorts = [ 47101 ];
```

## Build and install

With Nix:

```bash
nix build .#rdesk
./result/bin/rdesk
nix profile install .#rdesk
```

From a NixOS flake:

```nix
{
  inputs.rdesk.url = "github:brottman/rdesk";
  # ...
  programs.rdesk.enable = true;
  services.rdesk-host.enable = true;
}
```

Without Nix, install the Tauri runtime dependencies (`gtk3`, `webkitgtk_4_1`,
`libsoup_3`, `librsvg`, `openssl`, `pkg-config`) and, for H.264, FFmpeg with a hardware
encoder, then run:

```bash
npm install
npm run tauri build -- --no-bundle
```

The Tauri CLI merges `src-tauri/tauri.linux.conf.json`, which disables the Windows
service sidecars and uses the cross-platform build commands.

## Development

```bash
nix develop
npm install
npm run tauri dev
```

The capture smoke test is an example:

```bash
cd src-tauri
cargo run -p rdesk-core --example linux_capture_session
```

It enumerates displays, captures one frame through the detected backend, and writes
`/tmp/opencode/rdesk-linux-frame.jpg`. To exercise the service daemon without installing
a unit:

```bash
./target/debug/rdesk --linux-daemon --config /tmp/rdesk-host.json
```

## Troubleshooting

| Symptom | Check |
| --- | --- |
| `KDE screen capture failed` | Run inside a Plasma session. Verify `busctl --user introspect org.kde.KWin /org/kde/KWin/ScreenShot2` works. |
| `GNOME Shell declined the screenshot request` | Verify the session is GNOME and the Shell screenshot D-Bus service is reachable; on GNOME X11 the X11 backend can be selected by setting `XDG_CURRENT_DESKTOP`/`XDG_SESSION_TYPE=x11`. |
| `grim` error on Sway/Hyprland | Install `grim` and verify `WAYLAND_DISPLAY` is set in the host environment. |
| Monitor list is wrong | Run `kscreen-doctor -j`, `wlr-randr --json`, or `xrandr --query`; the app reads their geometry. |
| Hardware H.264 not used | Run `ffmpeg -hide_banner -encoders | grep h264` and check the host log for `Linux hardware video encoder` or `hardware H.264 unavailable`; set `RDESK_LINUX_H264_ENCODER` if needed. |
| Pointer moves to the wrong place | Multi-monitor layouts with fractional scaling are approximate; the host maps the selected monitor onto the absolute uinput range. |
| No remote input | Check `/dev/uinput` permissions and the `rDesk virtual keyboard` entry in `/proc/bus/input/devices`. In service mode check that the active session user has the `uaccess` ACL. |
| Service cannot route a connection | Check `journalctl -u rdesk-host`; the daemon needs `loginctl`/systemd-logind and an active graphical session. |
| Pre-login screen is black | The display-manager greeter compositor may not expose its capture API to that user session; X11 greeters work via `XGetImage`, while some Wayland greeters restrict capture. |
| Host stops when the app closes | Expected for the in-process GUI host. Use `services.rdesk-host.enable` / `rdesk --linux-daemon` for boot and pre-login hosting. |
| Black or stale frames | KWin/GNOME/grim can briefly interrupt capture during a lock, session switch, or compositor restart; rDesk retries three times before ending the session. |
