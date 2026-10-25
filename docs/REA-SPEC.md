# REA recreation spec

This document records how the Rottman Desk recreation was derived, what was observed, and
what was deliberately not copied. It is both a design record and a limitation statement.

## 1. Target and tooling

| Item | Value |
| --- | --- |
| Target | RustDesk 1.5.0+68 (installed application) |
| Install path | `C:\Program Files\RustDesk` |
| Native core | `librustdesk.dll`, 40,680,304 bytes, SHA-256 `da4889603c26c6c29fdaa4bb3aec857f9e714e9e795a2c031184bff78fe7c597` |
| Launcher | `RustDesk.exe`, 369,520 bytes, SHA-256 `7f6d1e09e5a9924f567962aa57a6b126b409bed4775d98074c727420438768dc` |
| REA version | `rea-agents` 6.7.0 |
| Reference source | `rustdesk/rustdesk`, commit `828d1101afd2e656eb1c1d18511009bdf5336238`, used read-only for UI measurements |
| Analysis date | 2026-10-22 |

Raw evidence lives in [`docs/evidence/`](evidence/). The main evidence records are:

| Evidence | ID | What it supports |
| --- | --- | --- |
| REA JavaScript application analysis | `ev_93c8dd91403f2bb46d4e8bb2323591118cd7d16a7cea260eecb5a80cb0fd3706` | Installed app inventory; Flutter asset/JS surface; no Electron IPC |
| REA Rust binary inspection | `ev_f9d23909079a3c68917a227b854b7efa8e23500bb43dc4f3bc9b814e47b27584` | PE identity and absence of `.dep-v0` Cargo metadata |
| REA PE resource inspection | `ev_ed1a2e6dfef31cbe72e92d1c3f0c843d3a33e3e0724eac022ffe2a09af88ef2c` | PE32+ resources, version payload, 48×48 icon group |

Exact commands:

```powershell
npx -y rea-agents@latest analyze "C:\Program Files\RustDesk" --format json
npx -y rea-agents@latest inspect-rust-binary "C:\Program Files\RustDesk\librustdesk.dll" --format json
npx -y rea-agents@latest inspect-pe-resources "C:\Program Files\RustDesk\RustDesk.exe" --format json
```

## 2. What REA established

### Observed

- The installation is a **Flutter desktop app**: `flutter_windows.dll`, Flutter plugin
  DLLs, `librustdesk.dll`, and `data/flutter_assets/` are present.
- `analyze` inventoried 3 JavaScript assets: `AssetManifest.json`, `FontManifest.json`,
  and `wakelock_plus/assets/no_sleep.js`. The JS graph had no Electron preload, IPC, or
  renderer-to-main surface. This is consistent with a Flutter application, not Electron.
- `librustdesk.dll` is a 64-bit PE (`amd64`). It has no `.dep-v0` Cargo-auditable section,
  so REA could not recover a crate list or compiler commit.
- `RustDesk.exe` is PE32+ with an icon resource group and version strings identifying
  RustDesk 1.5.0+68.
- The product has a large multi-feature UI: remote control, file transfer, address book,
  terminal, port forwarding, camera view, settings. This recreation scopes to remote
  control.

### Not established

- Dart/Flutter application logic was not decompiled. REA's validated Flutter support in
  this version is APK-oriented; the installed target is a Windows Flutter build. No
  attempt is made to claim protocol or algorithm recovery from Dart snapshots.
- The native core's dependencies and function behavior were not recovered. There was no
  Cargo metadata section, and deep native analysis would require Ghidra/IDA/Hopper.
- Runtime behavior was not captured from the installed app. The app was running as a
  background tray/service-style process and no main window was exposed to the capture
  probe. UI measurements were therefore corroborated against the public source tree.
- RustDesk's wire protocol, encryption, codecs, and relay behavior were not reused. This
  project implements its own simple protocol described in
  [`ARCHITECTURE.md`](ARCHITECTURE.md).

## 3. UI observations

The visual system is inspired by the installed 1.5.0 dark theme. Values below were read
from the public reference source (`flutter/lib/common.dart`, commit above) and compared
with the product's visible identity on Windows.

| Token | Observed value | Use in Rottman Desk |
| --- | --- | --- |
| Accent | `#0071FF` | Primary buttons, active navigation, focus rings |
| Accent (button) | `#2C8CFF` | Gradient button top |
| ID color | `#00B6F0` | Device ID digits |
| Dark background | `#18191E` | App background |
| Dark panel | `#24252B` | RustDesk dark `colorScheme.background` / card base |
| Surface hover | `#2D2E35` | Hover states |
| Border | `#555555` / white 24% | Panel borders in dark mode |
| Success | `#32BEA6` | Ready/online indicators |
| Error | `#E04F5F` | Disconnect, destructive actions |
| Home left pane | ~200 px; 57 px ID board; 2 px accent rule | Reinterpreted as a 384 px “This device” card with the same visual hierarchy |
| Password | Masked by default; reveal/copy/rotate | Same behavior in the host card and settings |

### Layout decisions

- The original has a left device pane (ID/password/status) and a right connection pane.
  Rottman Desk keeps that two-panel split and adds a narrow product navigation rail, making
  settings and future features discoverable without a second window.
- The remote session is a full-window viewer with a top toolbar, matching the
  RustDesk-style session chrome (peer, encrypted badge, stats, quality, control,
  fullscreen, disconnect).
- File Transfer and Address Book are visible as **Soon** items to make the scope
  explicit, rather than shipping dead buttons that look functional.
- No RustDesk icons, logo, or trademark artwork are copied. The Rottman Desk mark is an
  original SVG; icons come from lucide-react.

## 4. Feature matrix

| Capability | RustDesk 1.5.0 (observed) | Rottman Desk MVP |
| --- | --- | --- |
| 9-digit ID | Yes | Yes, random and persisted |
| Password authentication | Yes | Optional fallback, password-proof handshake |
| Host approval | Not independently verified | Yes: Accept/Deny prompt + 6-digit code |
| Approver identity | N/A | Host user decision; X25519 ephemeral session |
| LAN discovery | RustDesk rendezvous/relay ecosystem | UDP broadcast + direct IP:port |
| Internet relay / NAT traversal | Yes | Self-hosted relay; no NAT traversal or P2P |
| Screen capture | Flutter + native codecs | Windows Graphics Capture → JPEG |
| Cursor included | Yes | Yes (WGC cursor capture) |
| Multi-monitor | Yes | Yes; one monitor per session |
| Mouse/keyboard control | Yes | Yes, Win32 SendInput |
| View-only mode | Yes | Yes, host switch |
| Remember remote passwords | Not verified by this static pass | Yes, Windows DPAPI current-user encryption |
| Video codec | VP8/VP9/AV1/H.264/HEVC options | JPEG (baseline) |
| Audio | Yes | No |
| Clipboard sync | Yes | No |
| File transfer | Yes | No |
| Address book | Yes | Placeholder |
| Terminal / port forwarding / camera | Yes | No |
| Chat | Yes | No |
| UAC secure desktop | Partial/agent-dependent | No |
| Service/unattended mode | Yes | No |
| Mobile | Yes | No |
| Encryption | RustDesk protocol | AES-256-GCM; X25519/HKDF approval or PBKDF2 fallback |

## 5. Recreation contract

The implementation satisfies this contract:

1. A host on the LAN can display a stable 9-digit ID, a generated password, and readiness
   state.
2. Starting the host binds TCP 47100 and announces the ID over UDP 47101.
3. A viewer can resolve the ID on the LAN or use `IP:port` directly.
4. The viewer contacts the endpoint first and proves it speaks the Rottman Desk protocol
   before the UI asks for access; contact sends no credential.
5. Default access is host approval: an encrypted X25519 session, a host Accept/Deny
   prompt, and a matching 6-digit verification code on both screens. No password is
   required.
6. An optional password fallback uses a proof and never transmits the password; a wrong
   password is rejected.
7. After approval or password authentication, the viewer sees a live screen image,
   including the host cursor, and can change stream quality live.
8. Mouse movement, buttons, wheel, and keyboard events are injected on the host when
   remote input is enabled.
9. The host can disable remote input without ending the session; the viewer immediately
   shows view-only state.
10. After a successful **password-mode** session and the first frame, the viewer may offer
    to remember the remote machine's password. Nothing is written before contact; a saved
    password is stored as Windows DPAPI ciphertext keyed by the host's 9-digit ID,
    autofilled from Recent/Nearby, and removable from Settings. Approval-mode sessions do
    not prompt to save a password.
11. Stopping the host closes the listener and active session.
12. All remote-control records are encrypted and authenticated; the local frame bridge is
    loopback-only and token-protected.
13. The app clearly labels unimplemented RustDesk features as out of scope.

## 6. Deliberate differences

- **Protocol:** direct TCP + AES-GCM records, not RustDesk's rendezvous/relay protocol.
- **Codec:** JPEG (independent frames) rather than a predictive video codec. This trades
  bandwidth for simplicity and low integration risk.
- **Capture backend:** Windows Graphics Capture via `windows-capture`, selected after
  benchmarking GDI (which missed GPU-composited windows and capped near 7 fps) and xcap's
  per-call WGC path (about 12 fps end-to-end). The streaming WGC handler captured GPU
  windows and cursor at roughly 15–20 fps under motion in local testing.
- **UI composition:** an original React implementation with a navigation rail and
  expanded settings; the palette, typography hierarchy, and two-panel home are faithful
  to the observed product without copying source.
- **Scope:** LAN-first, explicit consent (Start), single viewer, no cloud.

## 7. Responsible-use notes

RustDesk is AGPL-licensed and its name is a trademark of Purslane Tech Pte. Ltd. This
project is not affiliated with RustDesk. REA analysis was performed locally on an
installed application for lawful interoperability and UI research. The recreation is
distributed under AGPL-3.0-or-later and must only be used on devices you own or are
authorized to control.
