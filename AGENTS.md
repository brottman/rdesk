# rDesk Repository Guide

rDesk is a RustDesk-inspired remote desktop built in pure Rust with eframe/egui. The desktop
app, capture, input, transport, relay, service, and agent code all live in the Cargo workspace.

## Version bump on every code change

Bump the patch version after every change to source, configuration, build scripts, or release
scripts. Do not leave a code change sitting under a version that has already been published:
each release is tagged with its version, so an old tag is invisible to running copies.

This is a Cargo workspace, so the crate version lives in one place and every member inherits it:

- `package.json` (`version`)
- `Cargo.toml` (`[workspace.package].version`)
- `Cargo.lock` (the `rdesk`, `rdesk-core`, `rdesk-agent`, `rdesk-service` and
  `rdesk-probe` package entries — each inherits `version.workspace = true`)

`npm run publish` publishes the version already in the tree and does not bump it. Bump the
version yourself before releasing. If a release already used the current version, bump again
before the next code change.

Documentation-only edits do not require a bump unless they change the build, release, or runtime
behavior.

## Checks

Run these before saying a change is done:

```bash
cargo test -p rdesk -p rdesk-core
cargo clippy -p rdesk -p rdesk-core --all-targets
```

On Windows also exercise the service/agent crates and installer build script; on NixOS
run `nix build .#rdesk`.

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

Keep only the relay person install file in `~/` on superheavy (the home folder), never
anything in `~/projects/`: a single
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

## Git workflow

- **After every change (code, configuration, documentation, etc.), commit and push to GitHub — do not wait to be asked.** Stage the changes with `git add -A` (keeping secrets and build artifacts out), write a descriptive commit message, and push the current branch to `origin`.
