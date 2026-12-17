#!/usr/bin/env bash
# Build rDesk as a standalone AppImage and copy it to ~/rDesk.AppImage.
#
#   npm run build:appimage
#   scripts/build-appimage.sh [--out /path/to/rDesk.AppImage]
#
# On NixOS the script re-execs itself inside `nix develop`, then uses the
# Tauri-built binary plus linuxdeploy/appimagetool to assemble the AppImage
# without relying on Tauri's NixOS-broken plugin discovery.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

log() { printf '%s\n' "$*" >&2; }
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

OUT="${RDESK_APPIMAGE_OUT:-$HOME/rDesk.AppImage}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      [[ $# -ge 2 ]] || die "--out needs a path"
      OUT="$2"
      shift 2
      ;;
    -h | --help)
      sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      die "unknown option: $1"
      ;;
  esac
done

# On NixOS the plain shell has no pkg-config/GTK development headers. Re-enter
# the project's Nix dev shell, which provides them.
if ! command -v pkg-config >/dev/null 2>&1; then
  if command -v nix >/dev/null 2>&1; then
    log "Entering Nix dev shell..."
    exec nix develop --command bash "$ROOT_DIR/scripts/build-appimage.sh" --out "$OUT"
  fi
  die "pkg-config is missing; install the Linux build dependencies first."
fi

CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/rdesk-appimage"
TOOLS="$CACHE/tools"
mkdir -p "$TOOLS"

download() {
  local url="$1" dest="$2"
  if [[ -s "$dest" ]]; then
    return
  fi
  log "Downloading $(basename "$dest")..."
  local tmp="${dest}.tmp.$$"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 -o "$tmp" "$url" || die "could not download $url"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$tmp" "$url" || die "could not download $url"
  else
    die "curl or wget is required to download AppImage tools."
  fi
  chmod +x "$tmp"
  mv -f "$tmp" "$dest"
}

LINUXDEPLOY="$TOOLS/linuxdeploy.AppImage"
PLUGIN_APPIMAGE="$TOOLS/plugin-appimage.AppImage"
download "https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-07333c6/linuxdeploy-x86_64.AppImage" "$LINUXDEPLOY"
download "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-x86_64.AppImage" "$PLUGIN_APPIMAGE"

# appimagetool shells out to `file`. NixOS dev shells don't carry it by default.
if ! command -v file >/dev/null 2>&1 && command -v nix >/dev/null 2>&1; then
  file_bin="$(nix build --no-link --print-out-paths nixpkgs#file 2>/dev/null | tail -n1)"
  if [[ -x "$file_bin/bin/file" ]]; then
    export PATH="$file_bin/bin:$PATH"
  fi
fi

log "Building rDesk..."
npm run tauri build -- --no-bundle

BIN="$ROOT_DIR/src-tauri/target/release/rdesk"
[[ -x "$BIN" ]] || die "built binary not found at $BIN"

# libayatana-appindicator is loaded with dlopen, so linuxdeploy won't see it.
APPINDICATOR_LIB=""
if command -v nix >/dev/null 2>&1 && [[ -d /nix/store ]]; then
  appindicator_out="$(nix build --no-link --print-out-paths nixpkgs#libayatana-appindicator 2>/dev/null | tail -n1 || true)"
  if [[ -n "$appindicator_out" && -e "$appindicator_out/lib/libayatana-appindicator3.so.1" ]]; then
    APPINDICATOR_LIB="$appindicator_out/lib/libayatana-appindicator3.so.1"
  fi
fi
if [[ -z "$APPINDICATOR_LIB" ]]; then
  for candidate in \
    /usr/lib/x86_64-linux-gnu/libayatana-appindicator3.so.1 \
    /usr/lib64/libayatana-appindicator3.so.1 \
    /usr/lib/libayatana-appindicator3.so.1; do
    if [[ -e "$candidate" ]]; then
      APPINDICATOR_LIB="$candidate"
      break
    fi
  done
fi

APPDIR="$ROOT_DIR/src-tauri/target/release/bundle/appimage/rDesk.AppDir"
rm -rf "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/lib" \
  "$APPDIR/usr/lib64" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/32x32/apps" \
  "$APPDIR/usr/share/icons/hicolor/64x64/apps" \
  "$APPDIR/usr/share/icons/hicolor/128x128/apps" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps"

cp "$BIN" "$APPDIR/usr/bin/rdesk"
chmod 755 "$APPDIR/usr/bin/rdesk"
cp "$ROOT_DIR/nix/rdesk.desktop" "$APPDIR/usr/share/applications/rdesk.desktop"
ln -s usr/share/applications/rdesk.desktop "$APPDIR/rdesk.desktop"
cp "$ROOT_DIR/src-tauri/icons/32x32.png" "$APPDIR/usr/share/icons/hicolor/32x32/apps/rdesk.png"
cp "$ROOT_DIR/src-tauri/icons/64x64.png" "$APPDIR/usr/share/icons/hicolor/64x64/apps/rdesk.png"
cp "$ROOT_DIR/src-tauri/icons/128x128.png" "$APPDIR/usr/share/icons/hicolor/128x128/apps/rdesk.png"
cp "$ROOT_DIR/src-tauri/icons/128x128@2x.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/rdesk.png"
cp "$ROOT_DIR/app-icon.png" "$APPDIR/rdesk.png"
ln -s rdesk.png "$APPDIR/.DirIcon"
cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$HERE/usr/bin/rdesk" "$@"
APPRUN
chmod 755 "$APPDIR/AppRun"

if [[ -n "$APPINDICATOR_LIB" ]]; then
  cp -L "$APPINDICATOR_LIB" "$APPDIR/usr/lib/libayatana-appindicator3.so.1"
  chmod 644 "$APPDIR/usr/lib/libayatana-appindicator3.so.1"
else
  log "Warning: libayatana-appindicator3.so.1 not found; tray icon may be unavailable."
fi

# Deploy shared-library dependencies into the AppDir. Disable AppImage output
# here: we bundle with the patched embedded appimagetool below.
log "Deploying libraries with linuxdeploy..."
if ! APPIMAGE_EXTRACT_AND_RUN=1 "$LINUXDEPLOY" --appimage-extract-and-run \
    --verbosity 1 --appdir "$APPDIR" >"$CACHE/linuxdeploy.log" 2>&1; then
  tail -80 "$CACHE/linuxdeploy.log" >&2
  die "linuxdeploy failed"
fi

# linuxdeploy intentionally skips some system libraries (X11, fontconfig,
# harfbuzz, fribidi, freetype, ...). NixOS does not keep those in /usr/lib, so
# copy every resolved dependency into the AppDir to make the bundle complete.
while IFS= read -r lib; do
  [[ -f "$lib" ]] || continue
  name="$(basename "$lib")"
  case "$name" in
    ld-linux* | libc.so* | libm.so* | libdl.so* | libpthread.so* | librt.so* | libresolv.so* | libutil.so*)
      continue
      ;;
  esac
  [[ -e "$APPDIR/usr/lib/$name" ]] || cp -L "$lib" "$APPDIR/usr/lib/$name"
done < <(ldd "$BIN" 2>/dev/null | awk '{for (i = 1; i <= NF; i++) if ($i ~ /^\//) { print $i; break }}')

TOOL_DIR="$(mktemp -d /tmp/rdesk-appimagetool.XXXXXX)"
trap 'rm -rf "$TOOL_DIR" /tmp/rdesk-appimage-tmp.AppImage' EXIT
log "Extracting appimagetool..."
(
  cd "$TOOL_DIR"
  APPIMAGE_EXTRACT_AND_RUN=1 "$PLUGIN_APPIMAGE" --appimage-extract >/dev/null 2>&1
) || die "could not extract appimagetool"
TOOL_PREFIX="$TOOL_DIR/squashfs-root/appimagetool-prefix"
[[ -x "$TOOL_PREFIX/AppRun" ]] || die "appimagetool-prefix missing after extraction"

mkdir -p "$(dirname "$OUT")"
APPIMAGE_TMP="/tmp/rdesk-appimage-tmp.AppImage"
log "Creating AppImage..."
ARCH="${ARCH:-x86_64}" "$TOOL_PREFIX/AppRun" "$APPDIR" "$APPIMAGE_TMP" >/dev/null
cp -f "$APPIMAGE_TMP" "$OUT"
chmod +x "$OUT"
log "Built $OUT"
sha256sum "$OUT"
