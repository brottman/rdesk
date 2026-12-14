# rDesk Repository Guide

rDesk is a RustDesk-inspired remote desktop built with Tauri 2 / React / TypeScript. The Rust
side owns the capture, input, transport, relay, and agent code; the React side owns the UI.

## Version bump on every code change

Versioning is by build number: the version is `1.0.<build>`, where `<build>` starts at 1
and increments by exactly 1 on every version bump (it replaced the old `0.3.x` patch
scheme at build 1 = `1.0.1`, chosen so it compares newer than every `0.3.x` release).
Increment the build number after every change to source, configuration, build scripts, or
release scripts. Do not leave a code change sitting under a build number that has already
been published: each release is tagged with its version, so an old tag is invisible to
running copies.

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

NSIS installers must be built on the Windows build host (`starship`). On Linux, `npm run publish`
copies the checkout to `C:/Users/Rottmans/projects/rdesk-build` on starship and builds there;
the separate build directory keeps the starship git checkout clean. Never edit files on starship
by hand to make a release work.

Publishing creates a GitHub release (`v<version>`) with the installer attached, so it needs a
`GITHUB_TOKEN` (or `GH_TOKEN`) with `contents: write` on `brottman/rdesk`. The repository must
stay public: the update check is unauthenticated and the app ships no token.

Keep only the relay person install file in `~/` on superheavy (the home folder, alongside
`rDesk-release.apk`), never anything in `~/projects/`: a single
`rdesk-<latest>-relay-<server>_<secret>.exe` built by renaming the published asset's
bytes locally. Do not leave generic setup copies (`rDesk_<version>_x64-setup.exe`),
release-asset-named copies (`rdesk-<version>.exe`), or `.sha256` sidecars in `~/` — those
names belong only to the GitHub release assets. The person file is made on superheavy
only: read `RELAY_SECRET` from `~/projects/dotfiles/.secrets/.env` in-process and rename
a local copy; never print, commit, or upload the secret (GitHub assets keep canonical
names and contain no baked relay secret).

## Android

`npm run build:apk` builds a signed release APK and copies it to `~/rDesk-release.apk`.
The Android build is a viewer only: `arboard`, `rfd`, `tauri-plugin-window-state`, and `ureq`
are desktop-only dependencies, capture and input fall back to the `not(any(windows, linux))`
stubs, and `updates_mobile.rs` stands in for the GitHub updater. Keep new UI code behind
`isMobilePlatform(local.platform)` when it assumes a host or the Windows service.

Signing uses `~/.android-keys/rdesk-release.jks`, created on first build. It is the only key
that can update an installed APK; losing it means those copies can never be updated in place.

## Git workflow

Do not commit or push unless the user explicitly asks. When asked to "commit everything" or
"save it", stage all tracked and untracked changes, commit with a descriptive message, and push.
