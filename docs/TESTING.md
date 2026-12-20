# Testing

## Automated checks

Run from the project root unless noted.

```powershell
npm run build

cd src-tauri
cargo test --lib
cargo test --lib capture_smoke_frame -- --ignored --nocapture

cd ..\relay
cargo test
```

Last verified results (2026-10-24):

- `npm run build`: TypeScript + Vite production build passed.
- `cargo test --lib`: **19 passed, 0 failed, 1 ignored** (including X25519 approval key
  agreement, password fallback, DPAPI roundtrip, relay URL/control parsing, and the legacy config migration).
- `cd relay && cargo test`: **4 passed**, including an in-process host/viewer pairing and
  bidirectional byte relay test.
- `cargo check`: passed with no warnings.
- Capture smoke test, release build, and installed-app checks below were verified on
  2026-10-22 and were not re-run for the relay change or the rDesk rename.

The ignored capture test requires an interactive Windows desktop:

```text
running 1 test
captured 1600x900 jpeg 114120 bytes at D:\rdesk-reference\capture-smoke.jpg
test engine::capture::tests::capture_smoke_frame ... ok
```

## Manual verification performed

These checks were run against the installed Windows build during development:

| Check | Result |
| --- | --- |
| Home screen loads with ID, direct address, masked password, display selector | Pass |
| Start host binds TCP `47100`; Stop releases it | Pass |
| Auto-start after restart | Pass |
| Pre-contact password gate | Password field absent until Continue succeeds |
| Contact failure | Unreachable port showed an inline error; no password field |
| Contact success | Showed “Remote device · Contacted” and then the access choices |
| Host approval | Host showed Accept/Deny with the same 6-digit code as the viewer |
| Approval accepted | Session opened with no password save prompt |
| Approval denied | Viewer stayed on home with “target machine declined” |
| Password fallback | Password field appeared only after choosing the fallback; session connected |
| Wrong password | Rejected; host shows authentication warning; viewer stays on home |
| Host → encrypted stream → local viewer | Pass |
| Windows Graphics Capture includes WebView2/Chrome/GPU windows and cursor | Pass (smoke JPEG) |
| Live session | 1600×900, 15–18 fps while changing, ~15–20 Mbps |
| Mouse input injection | Pass; host cursor moved to the normalized target |
| View-only switch | Pass; viewer showed “host disabled remote input” |
| Quality switch (Speed) | Pass; host output changed to 1280×720 and lower bitrate |
| Disconnect | Pass; viewer returned home; session ended |
| Recent session list | Populated after a successful connection |
| Remember remote password | **Remember password** toggle in the connect form; password saved automatically after the host accepts |
| Password prompt persistence | Saving wrote DPAPI ciphertext; reconnect did not re-prompt |
| Saved password autofill | Clicking a saved recent entry filled the password and connected |
| Forget saved password | Removed the entry and cleared the file list |
| Settings screen | Renders; network fields lock while hosting |

Self-connect on one machine was used for most checks. It creates a mirror and, when
remote input is enabled, a pointer feedback loop; that is expected and is why two-device
testing is recommended for latency/input evaluation.

## Two-device checklist

1. Put both Windows PCs on the same trusted LAN (or a VPN).
2. Install/run rDesk on both.
3. On the host, click **Start**. Approve the Windows Firewall prompt for **Private**
   networks. Confirm the host card says **Ready for connections**.
4. On the viewer, open **Nearby** and click **Scan LAN**; the host should appear within a
   few seconds. If not, enter `host-ip:47100` directly.
5. After contact, accept the prompt on the host (or enter the password and click **Use password**); compare the verification
   codes. Optionally repeat with **Use the host password instead**.
6. Verify:
   - remote screen updates,
   - host cursor is visible,
   - clicking and typing works after focusing the remote screen,
   - the viewer's **View only (all sessions)** switch in **Controls** toggles view-only
     for every open session; every session switches together and new sessions inherit the
     mode; it stops mouse, keyboard, wheel, and clipboard input while frames keep
     streaming, and turning it off restores control,
   - full control shows the floating **Full control** box in the lower-right corner of the
     remote desktop; view-only shows the full-width amber **VIEW ONLY MODE — input is not
     being sent to the remote host** banner, an amber outline around the remote view, and
     amber UI chrome,
   - while any host session is active (full control, view-only, or CLI/files tools), the
     host shows its floating **Remote control active** connection window with the peer label
     and mode; clicks pass through it, it stays visible when the host window is minimized or
     hidden in the tray, it hides when the session ends, and on a Windows service host it
     appears from the console-session agent even when the rDesk UI is not running,
   - moving the mouse or typing while view-only sends nothing to the host,
   - with a relay host on an older version, enabling remote update mode reveals/focuses
     the **Relay** tab on Home and shows an **Update** button only there over the host's
     card; clicking it talks directly to the host service without opening a session and
     sends the immediate update request (the host reports success or why it cannot
     self-update), and disabling update mode hides the Relay tab,
   - Speed/Balanced/Quality changes update the stream,
   - disconnecting returns to home and the host returns to listening.
7. Check latency by moving a window on the host and observing the viewer.

## Relay checklist

Run the relay locally first (`RELAY_SECRET=local-test-secret-123
RELAY_BIND=127.0.0.1:8790 cargo run`), then set both apps to `ws://127.0.0.1:8790`
with the same 16+ character relay secret.

1. Start the relay, then start hosting. The host card should show **Relay: connected**.
2. Stop the relay: the host should retry and show **Relay: offline** with one error toast,
   while LAN sessions keep working.
3. Restart the relay: the host should reconnect within 30 seconds without restarting.
4. From the viewer, enter the host ID with LAN discovery unable to see it (different
   network, or a VPN/firewall blocking UDP 47101). Contact should succeed through the
   relay and the approval code should match on both screens.
5. Run a full session over the relay: frames, input, quality switch, view-only, and
   disconnect. Latency should be about one extra RTT to the relay.
6. Stop the relay during a session: the viewer should report the host closed the
   connection; the host should return to listening and reconnect the relay.
7. Register the same ID twice (two hosts with the same ID): the second registration is
   rejected with an error and the first stays usable.
8. Use a wrong relay secret: both host registration and viewer contact fail with a
   clear message, not a timeout.

## Expected troubleshooting

| Symptom | Likely cause | Fix |
| --- | --- | --- |
| ID not found | UDP discovery blocked or different discovery ports | Use `IP:47100` directly; check firewall and settings |
| ID not found and relay configured | Host is not hosting, relay registration failed, or secrets differ | Check `Relay: connected` on the host, the relay logs, and that both secrets match |
| Relay connection refused/timeout | Relay down, wrong URL, or TLS not terminated | Check `RELAY_BIND`, Caddy, and that the app uses `wss://` |
| Relay says "already in a session" | A previous viewer has not finished tearing down | Wait a moment and retry; the host allows one viewer |
| Connection refused | Host not started, wrong port, or firewall | Start host; verify listener; allow the app on Private networks |
| Password rejected | Wrong password or host busy | Re-read the host password; wait for the active session to end |
| No frames | WGC failure, secure desktop, display disconnected | Check host status/toast; unlock the desktop; select the right display |
| Black frames | Protected content / lock screen / UAC secure desktop | Unlock; capture cannot bypass protected surfaces |
| Input does nothing | Host view-only, viewer's **View only** switch on, viewer not focused, or elevated target | Enable input, turn the viewer switch off, click the remote canvas, run at matching integrity |
| Low FPS when idle | WGC is change-driven | Expected; move the mouse/windows to generate frames |
| Stuck modifier key | Viewer closed while a key was held | Reconnect; press/release the key; backend releases on session end |
