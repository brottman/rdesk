# REA evidence bundle

This folder retains the local REA output used for the Rottman Desk recreation. It was
captured on 2026-10-22 against the RustDesk installation on this machine.

| File | Command | Notes |
| --- | --- | --- |
| `target-version.txt` | Target facts and evidence IDs | Clean human-readable summary |
| `rea-analyze-rustdesk.json` | `rea analyze "C:\Program Files\RustDesk" --format json` | Evidence `ev_93c8...`; Flutter asset/JS inventory |
| `rea-inspect-rust-binary.json` | `rea inspect-rust-binary ...\librustdesk.dll --format json` | Evidence `ev_f9d2...`; PE identity, no `.dep-v0` |
| `rea-rustdesk-pe-resources.json` | `rea inspect-pe-resources ...\RustDesk.exe --format json` | Evidence `ev_ed1a...`; PE resources/icon group |

## Limitations

- REA's JavaScript analyzer treats the Flutter application as a static JavaScript
  artifact container. The three discovered JS files are Flutter manifests and a
  wakelock shim; there is no Electron IPC surface.
- REA's Flutter support in this version is oriented toward Android APKs. This target is a
  Windows Flutter build, so Dart AOT recovery was not attempted.
- `librustdesk.dll` has no Cargo auditable section, so dependency names and compiler
  provenance are not recoverable with `inspect-rust-binary`.
- Deep native function recovery would require Ghidra/IDA/Hopper and was outside the
  scope of this recreation. The UI was corroborated against the public RustDesk source
  commit listed in `REA-SPEC.md`.

These files are retained so the evidence and its limits can be audited rather than
summarized away. See [`../REA-SPEC.md`](../REA-SPEC.md) for the interpretation and
[`../ARCHITECTURE.md`](../ARCHITECTURE.md) for the independent design.

The installed RustDesk binaries are **not** included in this repository. Only derived
metadata (hashes, sizes, resource facts) and REA result JSON are retained.
