# rDesk service mode

Goal: the host is reachable from boot through the lock screen, the Windows logon
screen, and UAC secure-desktop prompts, without the rDesk UI running. The UI stays
optional and is only needed for settings, approvals, and the viewer role.

This document is the implementation plan for that target. It is intentionally
separate from `ARCHITECTURE.md`, which describes the current single-process app.

## Status

- Design: this document.
- M0 (foundation) done: `rdesk-core` owns the protocol, crypto, capture,
  display, input, transport (`io`), host session, discovery, and the
  `HostEvents` / approval boundary. The egui desktop app implements the traits
  with UI events and owns its portable listener, discovery, and relay.
- M1 (service skeleton) done: `rdesk-service` installs/starts as `rDeskHost`
  (SYSTEM), loads `%ProgramData%\rDesk\config.json` with machine-scope DPAPI
  secrets, writes rotating logs, starts discovery and the TCP listener, and
  serves the ACLed `rdesk-host` and `rdesk-ui` pipes. `--console --data-dir`
  runs the same loop without elevation for testing; the legacy per-user config is
  imported on first run.
- M2 (agent) done: the service launches `rdesk-agent.exe` into the console
  session (SYSTEM token + `TokenSessionId`), the agent connects to
  `rdesk-host`, and the service proxies an accepted viewer byte-for-byte to
  `rdesk_core::host::session`. One session at a time; the agent is relaunched
  after each session. Password authentication works; approval prompts are
  denied with a log entry until the UI bridge lands in M3.
  Verified end-to-end from `--console` with a fake viewer: it received the
  58-byte `RTMNDESK` intro through the service → agent → host-session path.
- M3a (UI/approval bridge) done: `rdesk-ui` reports `ServiceStatus`, accepts
  `status` and `respond_approval`, and streams approval events; `rdesk-control`
  carries approval requests from the agent and returns the decision. With no UI
  attached, approvals are denied immediately. Verified with a fake UI/control
  client and with the real agent (UI saw `agentConnected` → `sessionActive` with
  peer → disconnected).
- M3b (production secure path, service side) done:
  - the agent uses `CaptureSession::start_desktop` — a GDI capture thread that
    follows the active input desktop (`Default`, `Winlogon`, UAC) and
    `InputWorker` — a dedicated thread that opens the input desktop with
    `DESKTOP_ALL_ACCESS` and injects from there.
  - installed-service test: a viewer authenticated with the host password,
    received 1600x900 frames at ~14 fps, and the input worker moved the cursor
    from `480x648` to `960x540`. The service was then uninstalled cleanly.
  - the secure primitives (GDI + input on Winlogon) were validated with the
    probe; UAC and `SendSAS` remain to be exercised.
- M4a (app service client) done: the desktop app detects `rdesk-ui`, merges the
  service host config/status into its home/settings screens, forwards approval
  prompts and decisions, and shows "managed by the Windows service" instead of
  local Start/Stop/host settings. The service reports live stats
  (`fps/kbps/width/height`) over the UI pipe; verified with a pipe client
  (14 fps, 1600x900, peer) and by launching the new app against the running
  service (`ui connected`).
- M4b (installer) done: NSIS is `perMachine`; the release installer
  (`scripts/build-windows.ps1` + `scripts/installer.nsi`) installs the pure-Rust
  desktop app as `rdesk.exe` with `rdesk-service.exe`/`rdesk-agent.exe`
  alongside it, using `/S /UPDATE` host-update semantics (no GUI relaunch), service registration,
  firewall rules, and uninstall cleanup. The service recreates the TCP/UDP rules for its configured ports at
  every start, so custom ports (for example using 8790 as the host port) are
  allowed too.
  A first per-machine install removes a legacy per-user install (HKCU location
  + `%LOCALAPPDATA%\rDesk`) while keeping its AppData config, which the service
  imports. Silent install, install-over-install,
  per-user → per-machine migration, and silent uninstall were verified: no
  leftover agent, service, rules, or install files.
- Updates with the per-machine installer: the app still downloads over HTTP
  and verifies SHA-256, then launches the setup through `ShellExecuteW` with
  the `runas` verb (a plain `CreateProcess` fails with 740 once the manifest
  requires elevation). Desktop self-updates use `/S /UPDATE /R` and relaunch the
  app as the signed-in user; host updates (service/agent and remote update
  requests) use `/S /UPDATE` and restart the service without opening the GUI on
  the host. The UI pipe now also allows interactive users and rejects non-console
  sessions, and the app retries the pipe after an update restart and re-reads
  service state; verified that the relaunched app reconnects and streams
  status/stats.
- The app can change the host password in service mode. Settings and the home
  password editor send `SetPassword`; the service persists it with machine
  DPAPI and new sessions use it. Verified end to end by changing the password
  from the Settings UI, confirming the old password no longer authenticates,
  and confirming the new one streams frames; the original was then restored.
- Approval prompts now close when the host resolves them itself. A correct
  password proof (or a timeout/viewer disconnect) calls the host's
  `close_approval`; the agent forwards `approval_closed` over the control pipe,
  the service drops the pending decision, and the UI removes the modal.
  Verified with a synthetic approval request: the prompt appeared and then
  disappeared on close.
- Remote sign-in is implemented. The viewer advertises the sign-in panel only when the
  agent reports `secureLogin` in `Hello`; the agent types the Windows account and password
  with `SendInput` on the active desktop and can generate Ctrl+Alt+Del with `SendSAS` when
  the machine policy allows it. The account and password are DPAPI-encrypted on the viewer
  in `login_credentials.json`, sent only on an explicit button press, and never logged by
  the host. The panel is available whenever the host allows input, but only the service
  agent advertises `secureLogin`; the portable WGC host cannot reach Winlogon or the UAC
  secure desktop, so there the panel only types into the current desktop.
- Host presence banner: the console-session agent draws its own native
  always-on-top, click-through **Remote control active** banner over the active
  desktop while a screen or tools session has control, labeled
  `Connected device: <hostname>` from the viewer's reported hostname. The agent
  reasserts its
  `HWND_TOPMOST` z-order after showing and once per second while visible so a
  newly shown inactive window cannot remain below normal desktop windows.
  View-only sessions stay
  silent: the banner is hidden/not shown when the primary viewer is in view-only
  mode, when only secondary view-only viewers remain, and the primary agent
  reports that visibility to the service UI. It does not depend on the rDesk UI
  process and disappears when the agent's session ends.
- Host settings are editable while the service is running. The app sends the
  full config; the service validates and persists it, and returns
  `restart_required` for port/relay/ID changes. Settings prompts before
  restarting; the service's detached helper stops and starts `rDeskHost`.
  Verified by moving the host port 47100 -> 47110 (prompt, restart, listener
  and firewall rule moved) and back; an allow-input change saved with
  `restart required: false` and no prompt. The device ID button remains
  service-managed for now.
- M4b remaining: Authenticode signing for the app/service/agent binaries, and
  signature verification before running a downloaded update; UAC secure-desktop
  and `SendSAS` validation. The installer itself is signed now.


## Service development

```powershell
cargo build -p rdesk-service

# Run the loop without elevation. Uses a temp data directory so it does not
# disturb the installed configuration. --no-agent leaves the UI/control pipes
# running without launching a session agent (useful for bridge testing).
.\target\debug\rdesk-service.exe --console --data-dir "$env:TEMP\rdesk-service-test"

# Install/remove the real service (elevated).
.\target\debug\rdesk-service.exe --install
.\target\debug\rdesk-service.exe --uninstall
```

`--install` seeds `%ProgramData%\rDesk\config.json` from the elevated user's
`%APPDATA%\com.rdesk.desktop\config.json`, protects the secrets with machine-scope
DPAPI, restricts the directory to SYSTEM/Administrators with `icacls`, and creates
the `rDeskHost` service. Logs are in `%ProgramData%\rDesk\logs\service.log`.



## Spike results

Run on the Windows 11 test machine with a temporary LocalSystem service that
launched the probe into the active console session (session 1).

- Service: session 0, `FALCON$`.
- Agent: session 1, window station `WinSta0`, initial desktop `Default`.
- **WGC from SYSTEM: works** (1600x900 JPEG frame produced).
- **GDI capture: works** (1920x1080, every pixel readable).
- **Raw `SendInput`: works** from the process on its launch desktop
  (`sent=1`, cursor moved).
- **`SendInput` after `SetThreadDesktop(OpenInputDesktop)` on the main thread:
  `ERROR_ACCESS_DENIED`**, even with read/write/switch access.
- **`SendInput` from a dedicated worker thread** that opens the input desktop
  with `DESKTOP_ALL_ACCESS`, calls `SetThreadDesktop`, then injects: **works**.
- `SoftwareSASGeneration = 1` on this machine, so services may send SAS.

Design consequences:

- Input injection must run on a **dedicated input thread** attached to the
  current input desktop with `DESKTOP_ALL_ACCESS`. Do not inject from a thread
  that has already done other desktop work (capture, etc.).
- Keep WGC for the portable app; the service agent currently uses the
  desktop-following GDI backend for every desktop because GDI can cross the
  Winlogon/UAC boundary. A future optimization can use WGC on `Default` and
  switch to GDI for secure desktops.
- **Secure-desktop probe passed**: the service launched a probe directly on
  `winsta0\winlogon`; after locking the workstation, GDI captured the full
  1920x1080 desktop and the dedicated input thread injected with `sent=1`. The
  desktop returned to `Default` on unlock.
- **Production path passed on Default**: the installed service, SYSTEM agent,
  desktop-following capture, password auth, and input worker worked end to end.
- Still to verify: UAC and `SendSAS`; monitor geometry changes across desktops.


## Linux service mode

On Linux `rdesk --linux-daemon` is the headless equivalent for boot and pre-login
hosting (see `docs/LINUX.md`):

- A root systemd service (`nix/linux/rdesk-host.service`) binds the normal host port,
  runs LAN discovery and the optional relay, and uses `systemd-logind` to find the active
  graphical session on the seat.
- It launches one `rdesk --linux-session-agent <fd>` helper per viewer as the active
  session's user over a socketpair, passing the greet/desktop environment through
  `/proc/<leader>/environ` (with fallback scanning). The helper therefore sees the
  greeter's or user's Wayland/X11/D-Bus session and runs the standard host session.
- Service mode has no UI approval prompt; approval requests are denied and viewers use
  the host password. Up to four viewers are handled at once. Configuration is shared
  from a root-only JSON file (`RDESK_CONFIG`, default `/var/lib/rdesk/config.json`).

Linux Dirty-region crops and automatic display resizing remain unimplemented; the host
streams full frames encoded as JPEG or FFmpeg hardware H.264.

## Non-goals for the first service release

- Audio and chat (not implemented).
- More than one host session at a time.
- RDP sessions / RDS multi-session remoting. The active console session is the
  target. Fast user switching is handled by following the console session, not by
  exposing every session.
- Windows Update runs use the session agent's SYSTEM token with the Windows
  Update Agent COM API (scan, download, install, then schedule a restart when
  required). Progress is logged to `%ProgramData%\rDesk\logs\windows-update.log`;
  only the installed Windows service supports the viewer request.
- Safe mode and BitLocker pre-boot (remote restart is supported through the
  authenticated viewer request path).
- Hosted relay or protocol changes. The existing rDesk protocol and relay are
  reused unchanged.

## Why a service alone is not enough

Session 0 isolation means a service cannot see or drive the interactive desktop.
`WTSQueryUserToken`, `SendInput`, Windows Graphics Capture, and the Windows
logon/secure desktops all belong to the console session. The service therefore
owns lifecycle and networking, and a separate **agent process running inside the
console session** owns capture and input.

## Topology

```text
SCM
 |
 v
rdesk-service.exe            SYSTEM, session 0, Automatic
 |  owns: TCP 47100, UDP 47101, relay registration,
 |         ProgramData config, logs, updates, firewall
 |
 |  named pipe \\.\pipe\rdesk-host
 v
rdesk-agent.exe              SYSTEM token, session = console session
 |  owns: active-desktop selection, WGC/GDI capture, JPEG,
 |         a dedicated input thread (SendInput), SendSAS
 |  runs host::session() over the pipe
 |
 |  named pipe \\.\pipe\rdesk-ui   (optional, one UI per console session)
 v
rDesk.exe                    interactive user, viewer + settings + approval UI
```

The agent runs as SYSTEM **in the console session**, not in session 0. It does
not need the user's token: SYSTEM in session N can capture that session's active
desktop and inject input, including into elevated windows. Running a single
SYSTEM agent avoids a second user-mode capture path and makes lock/UAC/pre-login
one code path. A future clipboard/audio feature would add a user-mode companion,
but it is not needed for screen and input.

## Process lifecycle

### Boot

1. SCM starts the service. It loads `%ProgramData%\rDesk\config.json`, opens
   `\\.\pipe\rdesk-host` and `\\.\pipe\rdesk-ui`, starts the TCP listener,
   discovery, and relay registration.
2. The service finds the active console session (`WTSGetActiveConsoleSessionId`).
3. It duplicates its SYSTEM token, sets `TokenSessionId` to the console session,
   and calls `CreateProcessAsUserW` with `lpDesktop = "winsta0\\winlogon"` when no
   user is logged on, otherwise `"winsta0\\default"`. The agent gets the session
   id and the pipe name on its command line.
4. The agent connects to the host pipe, reports its session and desktop, and waits.
5. The service watches `WTSRegisterSessionNotification` events and the active
   desktop, and replaces the agent if it dies (exponential backoff).

### Viewer connects

1. The service accepts TCP (direct) or a relay tunnel and enforces one active
   session.
2. It creates a fresh instance of the host pipe, sends a short JSON hello with the
   peer address, and then copies bytes both ways between the TCP socket and the
   pipe.
3. The agent treats the pipe as `BoxedIo` and runs `engine::host::session`
   unchanged: intro, handshake, approvals or password, Hello/Start, capture and
   input.
4. On disconnect the service tears down the pipe and returns to listening.

The service owns the port so it can answer before logon. It never inspects the
encrypted payload; the rDesk protocol stays end to end.

### Desktop changes

The agent must follow the **input desktop**, not just the session:

- `OpenInputDesktop` + `GetUserObjectInformationW(UOI_NAME)` tells it whether the
  active desktop is `Default`, `Winlogon`, or `Winlogon\SecureDesktop` (UAC).
- On `Default`, use Windows Graphics Capture as today.
- On `Winlogon`/`SecureDesktop`, WGC and DXGI duplication are not usable. Switch
  the capture thread with `SetThreadDesktop(OpenInputDesktop())` and use the GDI
  BitBlt backend (`GetDC(NULL)` on that desktop), including the cursor.
- Watch for changes by polling `OpenInputDesktop` about every 250-500 ms and by
  handling `WTS_SESSION_LOCK` / `WTS_SESSION_UNLOCK`. Switching capture back to
  WGC happens on return to `Default`.
- Never call `SwitchDesktop` just to capture. It is user-visible and can change
  the host's state. Only capture the desktop that is already active.
- On the logon desktop there is no user profile; keep the agent self-contained
  (no AppData writes, no user DPAPI, no user UI).
- `Ctrl+Alt+Del` is sent with `SendSAS(FALSE)` from the SYSTEM agent. This
  requires `SeTcbPrivilege` and the `SoftwareSASGeneration` policy; the installer
  and service must set/verify that policy. `SendInput` cannot generate SAS.

Monitors on the secure desktop are usually a single virtual screen; the agent
should re-enumerate monitors after each desktop change instead of caching them.

### Logon, lock, logoff, fast user switching

- Lock/unlock: the agent stays alive; only the capture backend and desktop switch.
- Logon: the service sees the session change, restarts the agent with
  `winsta0\default` (or the agent simply follows `OpenInputDesktop`).
- Logoff: the console session remains but Winlogon becomes active; the agent is
  restarted against the logon desktop.
- Fast user switching: follow `WTSGetActiveConsoleSessionId`; stop the old agent
  in the previous session when it is no longer console. Do not expose non-console
  sessions in v1.
- Service stop/shutdown: send a cancel over the pipe, stop the agent, stop
  discovery/relay, release the port.

## Networking

- The service owns `host_port` (default 47100), `discovery_port` (47101), and the
  relay registration. It reuses the existing `rdesk_core::discovery` and
  `rdesk_core::relay` modules.
- The relay's host registration must exist before logon, so it belongs to the
  service, not the agent. The relay client moved into `rdesk-core`; the service
  registers at startup, feeds relay tunnels into the same viewer queue as TCP
  connections, and reports the live `relay` flag. Verified by connecting with
  the 9-digit ID through the relay (20 frames).
- The service routes every accepted stream to the console agent. If no agent can
  be started, it closes the connection with a host error event and a log line.
- The existing single-session limit is enforced by the service. One viewer, one
  agent session.

The `BoxedIo` abstraction already makes this cheap: `host::session` only needs a
read/write stream. The pipe is wrapped in a small Tokio adapter.

## IPC

Two named pipes, both owned by the service.

### Host pipe `\\.\pipe\rdesk-host`

- Server: service. Client: agent.
- DACL: SYSTEM and Administrators only. The agent is SYSTEM, so no user SID is
  needed.
- Handshake: a single JSON line from the agent
  (`{"agent":1,"session":1,"desktop":"default","pid":1234}`), a JSON reply, then
  raw bytes in both directions for one viewer. One pipe instance per viewer.
- The service verifies the client token: SYSTEM, session id matches the console
  session, and the executable is the installed `rdesk-agent.exe` under
  `%ProgramFiles%\rDesk`.
- The agent never listens on a network port.

### UI pipe `\\.\pipe\rdesk-ui`

- Server: service. Client: the interactive `rDesk.exe`.
- DACL: SYSTEM, Administrators, and `NT AUTHORITY\INTERACTIVE`; the service still
  checks that the client is in the console session and records its user SID.
- JSON lines both ways. Requests: `status`, `get_config`, `set_config`,
  `set_password`, `restart_service`, `respond_approval`. Events: `status`,
  `config`, `config_saved`, `restarting`, `password_set`, `request_error`,
  `approval_request`, `approval_closed`, `error`.
- `set_config` validates and persists the full host config with machine DPAPI.
  Port, ID, or relay changes return `restart_required`; the app prompts, then
  `restart_service` spawns a detached helper that stops and starts `rDeskHost`.
  Password, display, and input changes apply to new sessions without a restart.
- `set_password` validates the length, re-encrypts the value with machine DPAPI,
  writes `ProgramData\rDesk\config.json`, updates the shared config, and
  acknowledges with `password_set`. New agent sessions read the password from
  that shared config, so no service restart is needed.
- If no UI client is connected, password-authenticated sessions still work.
  Approval-mode sessions are denied after the normal prompt timeout and the event
  is logged. This matches the chosen "password-first, UI prompt when open" policy.

### Approval flow

1. The agent's host session emits an approval request through its `HostEvents`
   implementation.
2. The agent sends it over the host pipe. The service forwards it to the UI pipe.
3. The UI shows the existing Accept/Deny prompt and the verification code, then
   sends `respond_approval`.
4. The service returns the decision to the agent. If the UI disconnects, pending
   approvals are denied.
5. A password proof bypasses the prompt, exactly as today.

The agent needs a small native (Win32) approval window only if we later want
approval without the UI. That is deliberately out of scope for this plan.

## Configuration and secrets

Move host configuration out of the per-user AppData folder:

```text
%ProgramData%\rDesk\
  config.json          machine-wide host settings (SYSTEM: full, Users: read)
  config.bak.json      crash-safe backup
  saved_secret.bin     DPAPI machine-scope (SYSTEM only)
  logs\service.log     rotating diagnostic log
  logs\agent-<session>.log
```

- Host fields: `id`, `password`, `master_password`, `host_port`,
  `discovery_port`, `monitor_index`, `relay_url`, `relay_secret`, `auto_start`,
  `allow_secure_desktop`, `allow_sas`.
- `password`, `master_password`, and `relay_secret` are encrypted with
  `CryptProtectData(..., CRYPTPROTECT_LOCAL_MACHINE)`. Only SYSTEM can decrypt.
  The UI obtains the host password for display/copy over the authenticated UI
  pipe, not by reading the file; the master password is hidden from normal UI.
- Viewer-side data (saved remote passwords) stays in the per-user AppData as it
  is today; it is DPAPI user-scope and unrelated to hosting.
- One-time migration: on first service start, if ProgramData config is missing
  and `%APPDATA%\com.rdesk.desktop\config.json` exists, copy the host fields
  (not viewer saved devices) and log it. Never overwrite an existing
  ProgramData config.
- The UI must show which scope it is editing: "This device (service)" vs the
  per-user fallback.

## UI changes

The desktop app keeps the viewer and all per-user state. Host commands become
proxies:

- `start_host`, `stop_host`, `get_host_status`, `set_password`,
  `regenerate_password`, `regenerate_id`, `set_host_input_enabled`,
  `respond_connection_request` call the UI pipe when the service is present.
- If the service is not installed, fall back to the current in-process host so
  development and portable use still work. A single `service_status` command tells
  the UI which mode it is in.
- The home screen shows service state: `Service: running`, `Agent: session 1,
  default desktop`, `Secure desktop: available/denied`, `Viewer: connected`.
- Settings gains **Run at boot (service)**, **Allow secure desktop**, and
  **Allow Ctrl+Alt+Del (SendSAS)**. Those are machine-wide and require
  administrator confirmation.

## Installer and updates

Implemented:

- `scripts/build-windows.ps1` compiles `rdesk.exe`, `rdesk-service.exe`, and
  `rdesk-agent.exe` and passes them to `scripts/installer.nsi`, which installs
  all three side by side in `%ProgramFiles%\rDesk`. The service resolves the
  agent next to its own executable.
- NSIS is `perMachine` (Program Files, HKLM) and requires elevation.
- `scripts/installer.nsi` handles the upgrade and uninstall lifecycle:
  - `SecInstall` stops stale executables, runs the previous
    `rdesk-service.exe --uninstall` before replacing files, removes a legacy
    per-user install (`HKCU\Software\rDesk\Desk` location, falling back to
    `$PROFILE\AppData\Local\rDesk`), writes the per-machine installation and
    uninstaller registry entries, and removes stale shortcuts. Its AppData
    config is kept so the service imports the existing host identity, password,
    and relay settings.
  - The install section clears old `rDesk Host` rules, then runs
    `rdesk-service.exe --install` to register and start `rDeskHost`. The service
    creates the TCP/UDP rules for its **configured** host and discovery ports on
    all profiles (Domain, Private, and Public), so a custom port is not left
    blocked. The host is password/approval protected, but this means the port is
    reachable on whichever network the machine uses.
  - The `Uninstall` section stops the app and agent, runs
    `rdesk-service.exe --uninstall`, removes the firewall rules, binaries,
    shortcuts, and registry keys.
- Uninstall keeps `C:\ProgramData\rDesk` (host config and saved secrets) by
  design; the per-user AppData viewer config is untouched.
- `install_update` launches the downloaded setup with `ShellExecuteW`/`runas`
  so Windows shows the elevation prompt; `CreateProcess` would fail with
  error 740. Host updates run `/S /UPDATE` and restart the service without
  opening the GUI; desktop self-updates add `/R` to relaunch the app through
  `RunAsUser` (not elevated).
- Upgrading from 0.1.9 or earlier: those builds launched the installer with
  `CreateProcess`, which Windows refuses for the per-machine setup (error 740)
  and never shows UAC. `scripts/bridge-installer.nsi` (publish with `-Bridge`)
  wraps the setup in an asInvoker launcher that re-launches itself through
  `ShellExecute "runas"`; old builds can start it, it shows the normal
  elevation prompt, then runs the embedded setup. 0.1.11 and 0.1.12 are
  published this way, so 0.1.9 machines update in one step. The plain setup is
  uploaded alongside as `rdesk_setup-<version>.exe` for manual installs; the
  update parser ignores that name. The installer removes the legacy per-user
  copy and keeps its AppData config.
- Once all machines run 0.1.11 or newer, later releases can be published
  without `-Bridge`: the app's own updater requests elevation with
  `ShellExecute` and can run the per-machine setup directly.

Still required before shipping:

- Authenticode-sign the app, service, and agent binaries inside the installer
  (the installer itself is signed); a SYSTEM service that can capture the screen
  is a high-value target, and unsigned binaries can still be flagged.
- Verify the installer's Authenticode signature before running it. The current
  SHA-256 check is not sufficient for SYSTEM execution, and the update host is
  still plain HTTP. Prefer having the service run update checks/installs in a
  later milestone; today the user-scope app downloads and elevates.

## Security model

Threats and mitigations:

- **Local unprivileged user connecting to the host pipe** to hijack a session:
  pipe ACL SYSTEM-only; token and image-path verification.
- **Local user reading the host password**: machine DPAPI, never a plaintext
  config; UI pipe returns it only to the console-session interactive client.
- **Tampered update**: signed installer + signature verification, HTTPS for the
  update host (currently plain HTTP; at least add signing before enabling service
  updates).
- **Network attacker**: unchanged rDesk TLS/relay and AES-GCM session crypto; the
  service never sees plaintext.
- **Agent crash / runaway capture**: service restarts with backoff, logs, and
  stops the agent when the service stops.
- **UAC/lock-screen capture is powerful**: gate it behind an explicit machine
  setting, log every secure-desktop session, and keep the password requirement
  for unattended access.
- **SAS injection**: off by default; requires the policy and an explicit setting.

Residual risks: a compromised SYSTEM service means full machine compromise; this
is inherent to unattended remote control. Code signing, least-privilege IPC, and
audit logging are the mitigations.

## Code changes

### M0 - decouple the engine from the UI toolkit (no user-visible change)

- Move the protocol, crypto, capture, display, input, host session, discovery,
  and event boundary into the `rdesk-core` workspace crate so the desktop app,
  service, and agent share one implementation.
- Keep host-session code behind `HostEvents` and approval/deployment event
  boundaries instead of direct UI state.
- Pass config and secret paths explicitly instead of relying on toolkit-managed
  app paths.
- Make `host::session` and `host::run` reusable without a GUI runtime. The desktop
  app implements `HostEvents` with UI events and shared state.
- Keep `cargo test` and the current UI behavior green.

### M1 - service skeleton and installation

- New `crates/rdesk-service` binary using the `windows-service` crate and
  `windows-sys` WTS features.
- Service install/uninstall/console-mode flags (`--install`, `--uninstall`,
  `--console` for debugging).
- ProgramData config/secret/log paths and migration.
- Named pipe framing and ACLs; `sc` recovery; firewall rules; NSIS hooks;
  per-machine bundle.
- At this point the service only logs and supervises; no capture yet.

### M2 - agent + routing on the default desktop

- New `crates/rdesk-agent` (or a `--agent` mode on the service binary; prefer a
  separate binary for a smaller trust surface).
- Service launches the agent with the SYSTEM console-session token.
- Service accept loop -> pipe -> `host::session`; password auth works.
- Default-desktop capture and input via the existing engine.
- UI pipe for status/start/stop/approval; the egui app proxies it.
- One-session limit, relay/discovery in the service.

### M3 - secure desktop, logon screen, UAC, SAS

- Active-desktop watcher and GDI secure-desktop backend: **done** in the agent
  (`CaptureSession::start_desktop`).
- Dedicated input thread attached to the active input desktop with
  `DESKTOP_ALL_ACCESS`: **done** (`InputWorker`).
- Agent restart/follow across logon/lock/logoff and fast user switching.
- `SendSAS`, `SoftwareSASGeneration` policy, settings and audit logs.
- Approval forwarding to the UI when open, deny-with-timeout otherwise.
- UAC and SAS validation remain.
- Manual test matrix (below).

### M4 - updates, hardening, release

- Signed binaries and signed-installer verification.
- Service-driven update with stop/restart.
- Crash recovery, log rotation, ACL review, uninstall cleanup.
- README/architecture updates and a migration note.

## Test matrix

Automated:

- Config migration, DPAPI machine-scope round trip, pipe framing, ACL/token
  checks, desktop-name parsing, SAS policy reader. Unit tests only; no test may
  actually change the host desktop or inject input on a developer machine.

Manual (two machines, console session):

- Boot with no user logged on: viewer sees the logon screen, password auth.
- Log in: capture switches to the user desktop, input works.
- Lock/unlock: capture follows Winlogon and back.
- UAC prompt: capture and input work on the secure desktop; cancel returns to
  Default.
- Ctrl+Alt+Del with SAS enabled/disabled.
- Log off, fast user switch, RDP disconnect.
- Agent kill: service restarts it; active viewer gets a clean close.
- Service kill/restart, reboot, uninstall/reinstall, in-place update.
- UI closed: password sessions work; approval sessions are denied.
- UI open: approval prompt and code work; UI disconnect denies pending prompts.
- Non-console session viewer is rejected.
- Non-admin local user cannot open either pipe or read the host password.

## Open questions

1. **Update transport** (resolved for now): keep the existing HTTP update host
   until the service path is ready for wider distribution. Before the service is
   allowed to install an update as SYSTEM, verify the SHA-256 **and** the
   Authenticode signature of the installer. HTTPS remains a prerequisite for
   distributing this beyond trusted networks.
2. **SAS policy**: enabling `SoftwareSASGeneration` is a machine-wide security
   change. Keep it strictly opt-in per machine and default it off.
3. **UI scope**: install the UI per-machine along with the service, but run it as
   the logged-in user. The viewer and per-user saved passwords stay user-scope.
4. **Fallback host** (resolved): keep the current in-process host as the portable
   and development fallback. When the service is installed, the UI shows which
   mode it is using and proxies host commands to the service.
