# rDesk Repository Guide

rDesk is a RustDesk-inspired remote desktop built with Tauri 2 / React / TypeScript. The Rust
side owns the capture, input, transport, relay, and agent code; the React side owns the UI.

## Version bump on every code change

Bump the patch version after every change to source, configuration, build scripts, or release
scripts. Do not leave a code change sitting under a version that has already been published:
the update folder compares file names, so an old version is invisible to running copies.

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

## Git workflow

Do not commit or push unless the user explicitly asks. When asked to "commit everything" or
"save it", stage all tracked and untracked changes, commit with a descriptive message, and push.
