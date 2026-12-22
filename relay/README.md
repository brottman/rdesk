# rDesk relay

A small reverse-tunnel relay that lets an rDesk host behind NAT accept sessions
over the internet **without port forwarding**.

The relay is a byte pipe. It never runs the rDesk handshake and never sees
plaintext: the host and viewer still perform the normal X25519 approval (or
PBKDF2 password proof) and AES-256-GCM record encryption end to end. The relay only
sees source addresses, device IDs, session timing, and ciphertext sizes.

```text
host    --outbound wss-->  /host      register ID, receive session tokens
host    --outbound wss-->  /data      one data tunnel per viewer
viewer  --outbound wss-->  /presence  online check
viewer  --outbound wss-->  /devices   list every host currently online
viewer  --outbound wss-->  /connect   pairing request (held until the host attaches)
viewer  --outbound wss-->  /connect   same socket becomes the data tunnel
```

Both sides make outbound connections to TCP 443, so client firewalls, CGNAT, and
most corporate networks need no changes. Only the relay needs a public address.

## What this does not do

- **No hole punching / P2P.** All session bytes traverse the relay. There is no STUN,
  ICE, or direct fallback. That is the next step; the relay is the fallback that
  makes it work everywhere first.
- **No accounts or per-device identity.** One shared `RELAY_SECRET` authenticates
  clients. Anyone with the secret can register a device ID or attach to an online
  host. Use a long random secret and keep it to your own devices; if you need a
  multi-tenant service, add per-device credentials before exposing it publicly.
- **No bandwidth control.** The relay forwards at line rate. A Balanced session is
  roughly 5–20 Mbps, so internet egress is the dominant cost.
- **No TLS termination in the binary.** Run it behind Caddy/nginx/a load balancer.
  Binding the plain WebSocket port to the public internet is not supported.

## Build

```bash
cd relay
cargo build --release
```

The binary is `relay/target/release/rdesk-relay`.

## Configuration

| Variable | Default | Purpose |
| --- | --- | --- |
| `RELAY_BIND` | `127.0.0.1:8790` | Listen address. Keep it on loopback behind a TLS proxy. |
| `RELAY_SECRET` | — | Shared secret. Required unless anonymous mode is enabled. Minimum 16 characters. |
| `RELAY_ALLOW_ANONYMOUS` | — | `1` disables the secret check. Local testing only. |
| `RELAY_MAX_PER_IP` | `24` | Concurrent sockets per source IP. |
| `RELAY_MAX_CONNECTIONS` | `2048` | Concurrent sockets total. |

Generate a secret and put the **same value** in the app under
**Settings → Network → Relay secret**:

```bash
openssl rand -hex 24
```

If you distribute rDesk to a fixed group (family, a small team), you can bake the
relay into the client instead of configuring every machine by hand. Build with:

```bash
RDESK_RELAY_URL='wss://relay.example.com' \
RDESK_RELAY_SECRET='<the same RELAY_SECRET>' \
npm run publish -- -NoPublish
```

or with Nix: `rdesk.override { relayUrl = "..."; relaySecret = "..."; }`. The values
are compiled into the binary and fill the relay fields on first launch; they remain
editable and are not re-applied after a user clears them. A compiled-in secret is
extractable from the binary, so it only deters casual scanning — rotate `RELAY_SECRET`
and ship a new build if it leaks.

## Deploy with Caddy (recommended)

Caddy obtains and renews the certificate and proxies WebSocket upgrades automatically.

The app validates the relay certificate against the public WebPKI roots, so use a
publicly trusted certificate (for example Let's Encrypt via Caddy). Self-signed
certificates are not supported unless you also replace the trust store in a custom build.

`/etc/caddy/Caddyfile`:

```caddyfile
relay.example.com {
    reverse_proxy 127.0.0.1:8790
}
```

Then in the app, set the relay server to `wss://relay.example.com`.

Systemd unit at `/etc/systemd/system/rdesk-relay.service`:

```ini
[Unit]
Description=rDesk relay
After=network-online.target
Wants=network-online.target

[Service]
Environment=RELAY_BIND=127.0.0.1:8790
Environment=RELAY_SECRET=replace-with-the-same-secret-as-the-app
ExecStart=/usr/local/bin/rdesk-relay
Restart=always
RestartSec=3
DynamicUser=yes
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
RestrictAddressFamilies=AF_INET AF_INET6

[Install]
WantedBy=multi-user.target
```

```bash
sudo install -m 0755 relay/target/release/rdesk-relay /usr/local/bin/
sudo systemctl daemon-reload
sudo systemctl enable --now rdesk-relay
```

Open 80/443 for Caddy. Do **not** open 8790.

### Docker

```dockerfile
FROM rust:1-slim AS build
WORKDIR /src
COPY relay ./relay
WORKDIR /src/relay
RUN cargo build --release

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 relay
COPY --from=build /src/relay/target/release/rdesk-relay /usr/local/bin/
USER relay
EXPOSE 8790
ENTRYPOINT ["/usr/local/bin/rdesk-relay"]
```

Run it on an internal network and let your TLS proxy reach `rdesk-relay:8790`.

## Using it

1. Host: **Settings → Network → Relay server** = `wss://relay.example.com`, relay
   secret = the server's `RELAY_SECRET`, then **Save** and **Start**.
   The This device card shows `Relay: connected` once registration succeeds.
2. Viewer: same relay URL and secret. Enter the host's 9-digit ID and continue.
   The viewer tries LAN discovery first, then the direct addresses the host
   advertised through the relay (LAN and Tailscale), and only then the relay
   itself.
3. The **Relay** tab lists every host currently registered with the relay (name,
   version, available/in-session state). It refreshes every 10 seconds. Hosts with
   active viewers remain clickable so additional viewers can join. The list is
   visible to anyone who has the relay secret.
3. A host that is not registered gets "device is not connected to the relay" instead
   of a timeout.

If the relay is unreachable the host keeps retrying with exponential backoff (1 s to
30 s) and shows a `Relay: …` error toast. LAN sessions keep working meanwhile.

## Protocol

All control frames are JSON text messages. The only binary messages are session
bytes. A session token is 24 random bytes (48 hex characters), single use, and
expires after 90 seconds.

| Endpoint | Auth | Behavior |
| --- | --- | --- |
| `GET /host?id=<9 digits>&name=<label>&version=<app version>&addrs=<ip:port,...>` | Bearer | Registers the ID. Replies `{"t":"ready"}`, then one `{"t":"session","token":"…"}` per viewer. Closes on duplicate registration. `name`, `version`, and `addrs` are optional. |
| `GET /presence?id=<9 digits>` | Bearer | Replies `{"t":"presence","online":bool}` and closes. |
| `GET /devices` | Bearer | Replies `{"t":"devices","devices":[{"id","name","version","addrs","busy"}]}` and closes. Lists every registered host, sorted by name. `addrs` are the host's LAN/VPN addresses; `busy` means one or more viewers are pairing or in session. |
| `GET /connect?id=<9 digits>` | Bearer | Pairs with the registered host. Replies `{"t":"error","message":"…"}` if the device is offline or already has four sessions, otherwise waits. |
| `GET /data?token=<48 hex>` | Bearer | Host side of a paired session. |

Pairing: the viewer's socket is held; the relay sends the token to the host's control
channel; the host opens `/data?token=…`; the relay sends `{"t":"attached"}` to both and
then splices binary messages until either side closes. Multiple viewers can pair with the
same ID concurrently (up to four, matching the host limit); each gets its own token and
tunnel. `/presence` stays online while viewers are connected.

## Operational notes

- **Region matters.** The relay adds one network RTT to every frame's path. Put it
  close to the host or viewer, not both far away.
- **Bandwidth.** At 10 Mbps a one-hour session moves ~4.5 GB. Size the VPS traffic
  quota accordingly; egress is usually the limiting cost.
- **TLS is not optional.** The shared secret travels in an `Authorization` header on
  every WebSocket upgrade. With `ws://` it is plaintext on the wire.
- **Logs** go to stderr with a Unix timestamp. They contain IPs, IDs, and session
  start/end events, but never frame content.
- **Restarting the relay** drops all sessions; hosts reconnect automatically within
  30 seconds.
- **Idle hosts stay registered.** The host pings the relay every 20 seconds and
  reconnects if the relay is silent for 75 seconds, so a laptop waking from sleep
  or a NAT mapping timing out does not leave the device silently offline.
- The relay has no persistence and no database. State is in memory.

## Tests

```bash
cd relay
cargo test
```

The app-side relay tests live in `crates/rdesk-core/src/relay.rs` and cover URL
normalization, endpoint construction, and control-message parsing.
