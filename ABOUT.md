About
=====

**rDesk** is a RustDesk-inspired remote desktop built with Rust and egui. It
supports encrypted live screen viewing and mouse/keyboard control between
trusted Windows and Linux machines on a local network or through a self-hosted
relay.

The app is an independent recreation, not a RustDesk fork and not affiliated with
RustDesk. See `NOTICE`, `LICENSE`, and `THIRD_PARTY_NOTICES.md`.

Quick start
-----------

    cargo run -p rdesk

Host: Start remote control, allow rDesk through the firewall on private networks,
then share the 9-digit ID and password. Viewer: enter the ID (or `IP:47100`), the
password, and connect.

For internet sessions, build and run the relay in `relay/`, then set the same relay URL
and secret on both machines under Settings → Network. No port forwarding is required.

Documentation
-------------

- `README.md` — features, setup, scope, limitations
- `docs/ARCHITECTURE.md` — protocol and component design
- `docs/SECURITY.md` — threat model and crypto details
- `docs/TESTING.md` — automated and two-device checks
- `relay/README.md` — self-hosted internet relay setup and protocol

License
-------

Proprietary. All rights reserved. See `LICENSE`.
