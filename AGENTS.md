# rDesk Repository Guide

rDesk is a RustDesk-inspired remote desktop built with Tauri 2 / React / TypeScript. The Rust
side owns the capture, input, transport, relay, and agent code; the React side owns the UI.

## Version bump on every code change

Bump the patch version after every change to source, configuration, build scripts, or release
scripts. Do not leave a code change sitting under a version that has already been published:
each release is tagged with its version, so an old tag is invisible to running copies.

This is a Cargo workspace, so the crate version lives in one place and every member inherits it:

- `package.json` (`version`)
- `package-lock.json` (both the root `version` and `packages[""].version`)
- `src-tauri/tauri.conf.json` (`version`)
- `src-tauri/Cargo.toml` (`[workspace.package].version`)
- `src-tauri/Cargo.lock` (the `rdesk`, `rdesk-core`, `rdesk-agent`, `rdesk-service` and
  `rdesk-probe` package entries — each inherits `version.workspace = true`)

`npm run publish` publishes the version already in the tree and does not bump it. Bump the
version yourself before releasing. If a release already used the current version, bump again
before the next code change.

A version bump also changes the root version in `package-lock.json`, which invalidates
`npmDepsHash` in `nix/package.nix`; refresh it with the hash Nix reports on the next
`nix build .#rdesk` (or `nix run .#rdesk`).

Documentation-only edits do not require a bump unless they change the build, release, or runtime
behavior.

## Checks

Run these before saying a change is done:

```bash
npx tsc --noEmit
npm run build
```

For Rust changes, also run:

```bash
cargo test --workspace --manifest-path src-tauri/Cargo.toml
cargo clippy --workspace --manifest-path src-tauri/Cargo.toml --all-targets
```

## Releases

Never publish a release (running `npm run publish` without `-NoPublish`, creating GitHub releases
or tags, or uploading release assets) until the user explicitly tells you to publish. Committing
code, bumping versions, and passing checks are not authorization to publish.

NSIS installers must be built on the Windows build host (`starship`). On Linux, `npm run publish`
copies the checkout to `C:/Users/Rottmans/projects/rdesk-build` on starship and builds there;
the separate build directory keeps the starship git checkout clean. Never edit files on starship
by hand to make a release work.

Publishing creates a GitHub release (`v<version>`) with the installer attached, so it needs a
`GITHUB_TOKEN` (or `GH_TOKEN`) with `contents: write` on `brottman/rdesk`. The repository must
stay public: the update check is unauthenticated and the app ships no token.

Keep only the relay person install file in `~/` on superheavy (the home folder, alongside
`rDesk-release.apk`), never anything in `~/projects/`: a single
`rdesk-<latest>-relay-<hash>.exe`. It is built by compiling the relay in, not by
renaming a generic asset: read `RELAY_URL`, `RELAY_SECRET` and
`RDESK_MASTER_PASSWORD` from `~/projects/dotfiles/.secrets/rdesk.env` in-process,
pass them as `RDESK_RELAY_URL` / `RDESK_RELAY_SECRET` / `RDESK_MASTER_PASSWORD`
to `npm run publish -- -NoPublish` (the
release script refuses to publish a baked-relay/baked-password build), and name the result with the
hash suffix (short SHA-256 of url+secret; the hash is a label only). Never print, commit, or upload the secret. Do not
leave generic setup copies (`rDesk_<version>_x64-setup.exe`), release-asset-named copies
(`rdesk-<version>.exe`), or `.sha256` sidecars in `~/` — those names belong only to the
GitHub release assets, which must never contain a baked relay secret.

## Android

`npm run build:apk` builds a signed release APK and copies it to `~/rDesk-release.apk`.
The Android build is a viewer only: `arboard`, `rfd`, `tauri-plugin-window-state`, and `ureq`
are desktop-only dependencies, capture and input fall back to the `not(any(windows, linux))`
stubs, and `updates_mobile.rs` stands in for the GitHub updater. Keep new UI code behind
`isMobilePlatform(local.platform)` when it assumes a host or the Windows service.

Signing uses `~/.android-keys/rdesk-release.jks`, created on first build. It is the only key
that can update an installed APK; losing it means those copies can never be updated in place.

## Git workflow

- **After every change (code, configuration, documentation, etc.), commit and push to GitHub — do not wait to be asked.** Stage the changes with `git add -A` (keeping secrets and build artifacts out), write a descriptive commit message, and push the current branch to `origin`.
