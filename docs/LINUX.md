# Linux host and viewer

rDesk runs natively on Linux through the same Tauri app. This page covers the Linux
backend, which is deliberately small compared with the Windows service/agent design.

## What works

- **Viewer:** connect to any rDesk host (Windows or Linux), stream frames, inject input,
  use the address book, saved passwords, relay, LAN discovery, and session tabs.
- **Host:** share the KDE Plasma 6 desktop. Capture uses KWin's ScreenShot2 D-Bus API;
  input uses uinput virtual devices. This works on Wayland and X11 Plasma sessions.
- **Encryption and approval:** identical to Windows. The Linux host is an in-process
  portable host, so it uses the same X25519/HKDF approval flow and AES-256-GCM records.

## What is Linux-specific

| Area | Implementation |
| --- | --- |
| Capture | `org.kde.KWin.ScreenShot2.CaptureScreen` (or `CaptureActiveScreen`) writes a raw image into a `memfd`; rDesk scales it to the preset width and JPEG-encodes it |
| Display enumeration | `kscreen-doctor -j`, then `xrandr --query`, then a 1920×1080 fallback |
| Input | `/dev/uinput` virtual mouse and keyboard created by `evdev` |
| Clipboard | `arboard`, using the Wayland data-control protocol with an X11/XWayland fallback |
| Saved passwords | AES-256-GCM with a per-user `secrets.key` (mode 0600) in the app config directory |
| Display resizing | Not supported; the viewer scales the frame |
| H.264 | Not supported; the host always sends full-frame JPEG |
| Secure desktop / login screen | Not supported; there is no service agent |

The Linux host does not use dirty-region frames. It reports full frames with the
`partial` flag cleared, which the viewer paints onto its persistent canvas exactly like
a full Windows frame.

## Requirements

- KDE Plasma 6 on Wayland or X11. ScreenShot2 is a KWin interface; GNOME and wlroots
  compositors are viewer-only.
- `kscreen-doctor` (from `plasma-workspace`) for monitor geometry. `xrandr` is a
  fallback for X11 sessions.
- Read/write access to `/dev/uinput` for the user running rDesk.

### Permissions

The NixOS module installs:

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
}
```

Without Nix, install the Tauri runtime dependencies (`gtk3`, `webkitgtk_4_1`,
`libsoup_3`, `librsvg`, `openssl`, `pkg-config`) and run:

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

It enumerates displays, captures one frame through KWin, and writes
`/tmp/opencode/rdesk-linux-frame.jpg`.

## Troubleshooting

| Symptom | Check |
| --- | --- |
| `KDE screen capture failed` | Run rDesk inside a Plasma 6 session. Verify `busctl --user introspect org.kde.KWin /org/kde/KWin/ScreenShot2` works. |
| Monitor list is wrong | Run `kscreen-doctor -j`; the app reads `outputs[].pos` and `outputs[].size`. |
| Pointer moves to the wrong place | Multi-monitor layouts with fractional scaling are approximate; the host maps the selected monitor onto the absolute uinput range. |
| No remote input | Check `/dev/uinput` permissions and the `rDesk virtual keyboard` entry in `/proc/bus/input/devices`. |
| Host stops when the app closes | Expected: the Linux host is in-process, not a service. |
| Black or stale frames | ScreenShot2 captures the active screen. A locked session or a compositor restart can interrupt capture; rDesk retries three times before ending the session. |
