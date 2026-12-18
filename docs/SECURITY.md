# Security notes

rDesk is a remote-control tool. It is powerful by design: a viewer who authenticates
can see the host's screen and, when enabled, control its mouse and keyboard. Use it only
on devices you own or are explicitly authorized to access.

## Trust model

- The **host approval prompt is the primary authorization factor**. A viewer can request
  access, but the target machine must explicitly Accept. There is no account, certificate
  authority, or cloud identity.
- An **optional host password** remains available for unattended access and saved
  credentials. It is not required for normal approval-based connections.
- The network path is **not trusted**. Screen frames, input events, and control messages
  are encrypted and authenticated in transit.
- The **LAN discovery announcements are unauthenticated** metadata. A malicious peer can
  spoof an ID or hostname. In approval mode, the host sees the requesting IP and name, and
  both sides display a verification code; in password mode, the password proof is the
  boundary.
- The **host is the authority** for remote input. It can turn input off at any time and
  release held keys/buttons.
- The viewer is a local webview. Its frame/input bridge listens only on `127.0.0.1` and
  requires a per-session random token.
- An optional **self-hosted relay** is a *transport*, not a trust anchor. It authenticates
  clients with a shared secret and sees IDs, addresses, timing, and ciphertext sizes, but
  cannot read or modify session content undetected (AES-GCM). It can deny service or
  selectively drop traffic.

## Cryptographic design

| Step | Detail |
| --- | --- |
| Approval key agreement | Ephemeral X25519, HKDF-SHA256 with a 16-byte session salt, 32-byte key |
| Approval key confirmation | HMAC-SHA256 confirmations in both directions over the transcript |
| Approval authorization | Host UI Accept/Deny; 6-digit code derived from the session key on both screens |
| Password fallback | PBKDF2-HMAC-SHA256, 120,000 iterations, 16-byte random salt, 32-byte key |
| Password proof | HMAC-SHA256(key, context \|\| host challenge); constant-time verification |
| Records | AES-256-GCM, random 12-byte nonce per record, record kind as associated data |
| Local bridge | `ws://127.0.0.1:<ephemeral>` with a 48-hex-character random token, one connection |
| Relay transport | TLS (`wss`) to the relay; `Authorization: Bearer <RELAY_SECRET>`; single-use 24-byte session tokens; encrypted records are unchanged end to end |
| Saved viewer passwords | Windows DPAPI current-user encryption; base64 ciphertext in `saved_devices.json` |
| Saved Windows sign-ins | Windows DPAPI current-user encryption of the account and password together; base64 ciphertext in `login_credentials.json` |
| Replay resistance | Fresh salt/ephemeral key per TCP connection; TCP and GCM tags protect records |

### Limitations

- **Approval mode has no pre-shared identity.** The viewer cannot cryptographically prove
  that the endpoint is the intended machine before the host accepts. A LAN
  man-in-the-middle can establish separate sessions, but the 6-digit codes shown on the
  two screens will differ. Compare the codes if you need to detect that.
- **Password fallback has no forward secrecy.** The fallback key is derived from the
  password and salt; a future compromise of the password plus a recorded handshake could
  enable decryption of recorded traffic. Approval mode uses ephemeral X25519 keys.
- **Contact preflight is unauthenticated.** Before asking for approval or a password, the
  viewer connects and reads the host's public intro to confirm this is an rDesk
  endpoint. No credential or key confirmation is sent, and the probe is discarded.
  Contact only proves reachability/protocol, not identity.
- **Host password stored locally in plaintext.** The optional fallback password is in the
  host's config file so the host UI can display it. Use a dedicated password, restrict
  the Windows account, and enable BitLocker. Do not reuse credentials.
- **Saved viewer passwords depend on the Windows user profile.** Passwords saved for
  remote machines are encrypted with Windows DPAPI (current-user scope) and stored in
  `saved_devices.json`. The save prompt appears only after a successful authenticated
  session and the first frame is received; choosing “Not now” does not write anything.
  They cannot be decrypted by another Windows user or after a profile reset, and they are
  not synced. Remove them from Settings when no longer needed.
- **Saved Windows sign-ins are as sensitive as the account.** The viewer stores the
  Windows account and password with DPAPI and only sends them when the operator presses
  **Sign in**. They travel inside the normal AES-GCM session and the host does not log
  them, but the remote host (and the service agent's SYSTEM token) can observe typed
  input. Save sign-ins only for machines you own, and uncheck **Remember on this PC** on
  a shared viewer. The panel types into whatever field has focus on the remote screen;
  confirm the screen shows the Windows sign-in before sending. Settings lists saved
  sign-ins by host ID and can forget them without decrypting the account.
- **Approval requests can be repeated.** A malicious viewer can trigger the host prompt
  again after a Deny; there is no IP lockout in this MVP. Deny unexpected requests and
  stop hosting when unattended. Password attempts pay a 120k-round PBKDF2 cost and a
  450 ms delay, but also have no IP lockout.
- **No secure desktop.** UAC prompts, the lock screen, and protected content are outside
  the captured desktop. Input cannot reach elevated windows from a normal-integrity host.
- **The relay secret is shared, not per device.** Anyone who learns `RELAY_SECRET` can
  register a device ID, query presence, or race a session token. Use a long random secret,
  keep it on your own devices, and serve the relay over TLS. For multi-tenant use, add
  per-device credentials and authorization before exposing it publicly.
- **The relay is in the path.** It can observe traffic volume/timing, drop or delay
  frames, and deny sessions. The end-to-end AEAD prevents content disclosure and
  undetected modification, but not availability attacks. A relay operator who also
  controls DNS/TLS could present a fake viewer/host; approval mode's 6-digit code is the
  independent check.
- **Relay sessions depend on the shared secret, not on the approval prompt.** A viewer
  that holds the secret can reach the host's approval prompt from anywhere. Deny
  unexpected requests, and keep the relay private if the host ID is guessable.
- **No relay rate limiting beyond socket caps.** The relay limits concurrent sockets per
  IP, but not pairing attempts, bandwidth, or total traffic. Watch its egress.
- **No NAT traversal or P2P.** All relayed bytes traverse the server; there is no direct
  fallback after a failed punch. When the relay is down, internet sessions are down while
  LAN sessions continue.
- **`ws://` leaks the secret.** The secret is sent on every WebSocket upgrade. Use `wss://`
  (the UI accepts `ws://` for local testing only).

## Operational guidance

- Start hosting only when you intend to accept a session.
- Compare the verification code on the host prompt with the viewer before accepting.
- Deny unexpected connection requests. The prompt identifies the requesting IP/name.
- Use the viewer's **View only (all sessions)** switch when you only need to observe.
- Use the direct `IP:port` route on a trusted LAN or over a VPN.
- For internet sessions, run your own relay behind Caddy/nginx with a long random
  `RELAY_SECRET`, and use `wss://`. Do not expose the relay's plain WebSocket port.
- Treat the relay host as sensitive: it sees which IDs are online and when sessions run.
  Keep it patched, restrict SSH, and retain minimal logs.
- Allow only **Private** networks in the Windows Firewall prompt.
- Stop hosting when finished. Stopping also clears the auto-start preference.
- Watch the on-screen session banner and the host status. A connected viewer shows a
  session row with the peer name/address.
- Do not run the app as Administrator unless you understand the UAC/input implications;
  elevated hosts can control elevated windows, but they also increase impact if abused.
- Rotate the password after sharing it with someone who no longer needs access. Stop
  hosting first; the UI enforces this.
- Change the device ID if it is being spoofed or spammed on your LAN.

## Reporting

This is a local recreation, not a production security product. If you find a
vulnerability, document the reproduction steps and impact and report it privately to the
project maintainer. Do not test against machines or networks you do not own.
