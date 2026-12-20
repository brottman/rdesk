#!/usr/bin/env bash
# Build rDesk as a standalone AppImage and copy it to ~/rDesk.AppImage (on
# brian-laptop; from other hosts the result is also copied over SSH).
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

# Interactive progress display: a spinner with elapsed time for long steps, then
# a check or cross. Non-interactive runs print plain step lines instead.
PROGRESS_START=0
SPINNER_PID=""
cleanup_spinner() {
  if [[ -n "${SPINNER_PID:-}" ]]; then
    kill "$SPINNER_PID" 2>/dev/null || true
    wait "$SPINNER_PID" 2>/dev/null || true
    SPINNER_PID=""
  fi
}
trap cleanup_spinner EXIT

start_progress() {
  local label="$1"
  PROGRESS_START=$SECONDS
  if [[ ! -t 2 ]]; then
    log "$label..."
    return 0
  fi
  local frames=("⠋" "⠙" "⠹" "⠸" "⠼" "⠴" "⠦" "⠧" "⠇" "⠏")
  local start=$SECONDS i=0
  (
    trap 'exit 0' INT TERM
    while :; do
      printf '\r\033[K%s %s (%ds)' "$label" "${frames[i % ${#frames[@]}]}" "$((SECONDS - start))" >&2
      i=$((i + 1))
      sleep 0.15
    done
  ) &
  SPINNER_PID=$!
}

finish_progress() {
  local label="$1" ok="${2:-1}"
  local elapsed=$((SECONDS - PROGRESS_START))
  cleanup_spinner
  if [[ -t 2 ]]; then
    if [[ "$ok" -eq 1 ]]; then
      printf '\r\033[K✓ %s (%ds)\n' "$label" "$elapsed" >&2
    else
      printf '\r\033[K✗ %s (%ds)\n' "$label" "$elapsed" >&2
    fi
  elif [[ "$ok" -eq 1 ]]; then
    log "$label: done (${elapsed}s)"
  else
    log "$label: failed (${elapsed}s)"
  fi
}

run_step() {
  local label="$1"
  shift
  start_progress "$label"
  local status=0
  "$@" || status=$?
  if [[ $status -eq 0 ]]; then
    finish_progress "$label" 1
  else
    finish_progress "$label" 0
  fi
  return "$status"
}

run_logged_step() {
  local label="$1" logfile="$2"
  shift 2
  mkdir -p "$(dirname "$logfile")"
  start_progress "$label"
  local status=0
  "$@" >"$logfile" 2>&1 || status=$?
  if [[ $status -eq 0 ]]; then
    finish_progress "$label" 1
  else
    finish_progress "$label" 0
    tail -80 "$logfile" >&2 || true
  fi
  return "$status"
}

# Copy the finished AppImage into ~/ on brian-laptop. On brian-laptop itself this
# is a local copy; on another host it is transferred over SSH with rsync's live
# progress output. Set APPIMAGE_TARGET_HOST to override or empty to disable.
copy_to_brian_laptop() {
  local src="$1" name target_host
  name="$(basename "$src")"
  target_host="${APPIMAGE_TARGET_HOST-brian-laptop}"
  if [[ -z "$target_host" ]]; then
    log "AppImage copy skipped (APPIMAGE_TARGET_HOST is empty)"
    return 0
  fi
  if [[ "$(hostname -s)" == "$target_host" ]]; then
    local dest="$HOME/$name"
    if [[ "$src" != "$dest" ]]; then
      start_progress "Copying to $dest"
      if install -m 755 "$src" "${dest}.tmp" && mv -f "${dest}.tmp" "$dest"; then
        finish_progress "Copying to $dest" 1
      else
        rm -f "${dest}.tmp"
        finish_progress "Copying to $dest" 0
        die "could not copy AppImage to $dest"
      fi
    fi
    log "Available at $dest"
    return 0
  fi
  local remote_tmp="~/.${name}.tmp"
  log "Copying $src to ${target_host}:~/${name}..."
  if [[ -t 2 ]]; then
    if command -v rsync >/dev/null 2>&1; then
      rsync -a --human-readable --info=progress2 "$src" "${target_host}:${remote_tmp}" \
        || die "could not copy AppImage to ${target_host}"
    else
      scp -p "$src" "${target_host}:${remote_tmp}" \
        || die "could not copy AppImage to ${target_host}"
    fi
  else
    local logfile="${LOG_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/appimage-tools}/copy.log"
    if command -v rsync >/dev/null 2>&1; then
      run_logged_step "Copying AppImage to ${target_host}" "$logfile" \
        rsync -a --human-readable "$src" "${target_host}:${remote_tmp}" \
        || die "could not copy AppImage to ${target_host}"
    else
      run_logged_step "Copying AppImage to ${target_host}" "$logfile" \
        scp -p "$src" "${target_host}:${remote_tmp}" \
        || die "could not copy AppImage to ${target_host}"
    fi
  fi
  ssh "$target_host" "mv -f ~/.${name}.tmp ~/${name}" \
    || die "could not install AppImage on ${target_host}"
  log "Available at ${target_host}:~/${name}"
}

OUT="${RDESK_APPIMAGE_OUT:-$HOME/rDesk.AppImage}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      [[ $# -ge 2 ]] || die "--out needs a path"
      OUT="$2"
      shift 2
      ;;
    -h | --help)
      sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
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
LOG_DIR="$CACHE"
TOOLS="$CACHE/tools"
mkdir -p "$TOOLS"

download() {
  local url="$1" dest="$2"
  if [[ -s "$dest" ]]; then
    return
  fi
  local label tmp
  label="Downloading $(basename "$dest")"
  tmp="${dest}.tmp.$$"
  start_progress "$label"
  if command -v curl >/dev/null 2>&1; then
    if ! curl -fsSL --retry 3 -o "$tmp" "$url"; then
      finish_progress "$label" 0
      die "could not download $url"
    fi
  elif command -v wget >/dev/null 2>&1; then
    if ! wget -q -O "$tmp" "$url"; then
      finish_progress "$label" 0
      die "could not download $url"
    fi
  else
    finish_progress "$label" 0
    die "curl or wget is required to download AppImage tools."
  fi
  chmod +x "$tmp"
  mv -f "$tmp" "$dest"
  finish_progress "$label" 1
}

LINUXDEPLOY="$TOOLS/linuxdeploy.AppImage"
PLUGIN_APPIMAGE="$TOOLS/plugin-appimage.AppImage"
RUNTIME="$TOOLS/runtime-x86_64"
download "https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-07333c6/linuxdeploy-x86_64.AppImage" "$LINUXDEPLOY"
download "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-x86_64.AppImage" "$PLUGIN_APPIMAGE"
if [[ ! -s "$RUNTIME" ]]; then
  start_progress "Downloading AppImage runtime"
  runtime_tmp="${RUNTIME}.tmp.$$"
  runtime_url="https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"
  ok=0
  for _ in 1 2 3 4 5; do
    if command -v curl >/dev/null 2>&1; then
      curl -fsSL --retry 2 -o "$runtime_tmp" "$runtime_url" && ok=1 && break
    elif command -v wget >/dev/null 2>&1; then
      wget -q -O "$runtime_tmp" "$runtime_url" && ok=1 && break
    fi
    sleep 2
  done
  if [[ $ok -ne 1 || ! -s "$runtime_tmp" ]]; then
    rm -f "$runtime_tmp"
    finish_progress "Downloading AppImage runtime" 0
    die "could not download the AppImage runtime"
  fi
  mv -f "$runtime_tmp" "$RUNTIME"
  finish_progress "Downloading AppImage runtime" 1
fi

# appimagetool shells out to `file`. NixOS dev shells don't carry it by default.
if ! command -v file >/dev/null 2>&1 && command -v nix >/dev/null 2>&1; then
  file_bin="$(nix build --no-link --print-out-paths nixpkgs#file 2>/dev/null | tail -n1)"
  if [[ -x "$file_bin/bin/file" ]]; then
    export PATH="$file_bin/bin:$PATH"
  fi
fi

run_logged_step "Building rDesk" "$LOG_DIR/build.log" \
  npm run tauri build -- --no-bundle \
  || die "rDesk build failed"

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
if [[ -d "$APPDIR" ]]; then
  chmod -R u+w "$APPDIR" 2>/dev/null || true
fi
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
# libxkbcommon is compiled with a Nix-store path to the XKB rules. Bundle the
# rules and point XKB_CONFIG_ROOT at the AppDir copy so it works on machines
# that don't have that exact Nix store path.
XKB_SOURCE=""
if command -v strings >/dev/null 2>&1; then
  XKB_SOURCE="$(strings "$APPDIR/usr/lib/libxkbcommon.so.0" 2>/dev/null | grep -m1 -E '^/nix/store/.*/etc/X11/xkb$' || true)"
fi
if [[ -z "$XKB_SOURCE" || ! -d "$XKB_SOURCE" ]] && command -v nix >/dev/null 2>&1; then
  xkb_out="$(nix build --no-link --print-out-paths nixpkgs#xkeyboard-config 2>/dev/null | tail -n1 || true)"
  if [[ -n "$xkb_out" && -d "$xkb_out/share/X11/xkb" ]]; then
    XKB_SOURCE="$xkb_out/share/X11/xkb"
  fi
fi
if [[ -n "$XKB_SOURCE" && -d "$XKB_SOURCE" ]]; then
  mkdir -p "$APPDIR/usr/share/X11/xkb"
  cp -rL --no-preserve=mode,ownership "$XKB_SOURCE/." "$APPDIR/usr/share/X11/xkb/"
  chmod -R u+w "$APPDIR/usr/share/X11/xkb" 2>/dev/null || true
else
  log "Warning: XKB rules were not found; keyboard input may be unavailable."
fi

cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export XKB_CONFIG_ROOT="$HERE/usr/share/X11/xkb"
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
run_logged_step "Deploying libraries with linuxdeploy" "$CACHE/linuxdeploy.log" \
  env APPIMAGE_EXTRACT_AND_RUN=1 "$LINUXDEPLOY" --verbosity 1 --appdir "$APPDIR" \
  || die "linuxdeploy failed"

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

# WebKit dlopens libGL/libOpenGL for rendering. Pull them from the same
# libglvnd directory as the bundled libEGL/libGLX so the versions match.
GLVND_DIR=""
if command -v ldd >/dev/null 2>&1; then
  gl_path="$(ldd "$BIN" 2>/dev/null | awk '/libEGL\.so/ { for (i = 1; i <= NF; i++) if ($i ~ /^\//) { print $i; break } }' | head -n1)"
  if [[ -n "$gl_path" && -f "$gl_path" ]]; then
    GLVND_DIR="$(dirname "$gl_path")"
  fi
fi
if [[ -z "$GLVND_DIR" ]] && command -v nix >/dev/null 2>&1; then
  gl_out="$(nix build --no-link --print-out-paths nixpkgs#libGL 2>/dev/null | tail -n1 || true)"
  if [[ -n "$gl_out" && -d "$gl_out/lib" ]]; then
    GLVND_DIR="$gl_out/lib"
  fi
fi
if [[ -n "$GLVND_DIR" && -d "$GLVND_DIR" ]]; then
  for lib in libGL.so.1 libOpenGL.so.0 libGLESv1_CM.so.1 libGLESv2.so.2; do
    if [[ ! -e "$APPDIR/usr/lib/$lib" && -e "$GLVND_DIR/$lib" ]]; then
      cp -L "$GLVND_DIR/$lib" "$APPDIR/usr/lib/$lib"
    fi
  done
fi

TOOL_DIR="$(mktemp -d /tmp/rdesk-appimagetool.XXXXXX)"
trap 'cleanup_spinner; rm -rf "$TOOL_DIR" /tmp/rdesk-appimage-tmp.AppImage' EXIT

# Locate the squashfs appended to an AppImage runtime. Kernel binfmt handlers
# (NixOS's appimage-run) intercept execution before the runtime can see
# --appimage-extract, so unsquashfs is the portable extraction path.
squashfs_offset() {
  python3 - "$1" <<'PY'
import struct
import sys

data = open(sys.argv[1], "rb").read()
if data[:4] != b"\x7fELF":
    raise SystemExit(1)
if data[4] == 2:
    shoff = struct.unpack_from("<Q", data, 0x28)[0]
    shentsize = struct.unpack_from("<H", data, 0x3A)[0]
    shnum = struct.unpack_from("<H", data, 0x3C)[0]
else:
    shoff = struct.unpack_from("<I", data, 0x20)[0]
    shentsize = struct.unpack_from("<H", data, 0x2E)[0]
    shnum = struct.unpack_from("<H", data, 0x30)[0]
candidates = []
if shoff and shnum and shentsize:
    candidates.append(shoff + shnum * shentsize)
start = 0
while True:
    index = data.find(b"hsqs", start)
    if index < 0:
        break
    candidates.append(index)
    start = index + 1
for offset in candidates:
    if offset + 16 > len(data) or data[offset : offset + 4] != b"hsqs":
        continue
    block_size = struct.unpack_from("<I", data, offset + 12)[0]
    if block_size and block_size & (block_size - 1) == 0 and 4096 <= block_size <= (1 << 20):
        print(offset)
        raise SystemExit(0)
raise SystemExit(1)
PY
}

extract_appimagetool() {
  local unsquashfs_bin="${UNSQUASHFS:-}"
  if [[ -z "$unsquashfs_bin" ]]; then
    unsquashfs_bin="$(command -v unsquashfs || true)"
  fi
  if [[ -z "$unsquashfs_bin" ]] && command -v nix >/dev/null 2>&1; then
    local squash_out
    squash_out="$(nix build --no-link --print-out-paths nixpkgs#squashfsTools 2>/dev/null | tail -n1 || true)"
    if [[ -n "$squash_out" && -x "$squash_out/bin/unsquashfs" ]]; then
      unsquashfs_bin="$squash_out/bin/unsquashfs"
    fi
  fi
  if [[ -n "$unsquashfs_bin" ]] && command -v python3 >/dev/null 2>&1; then
    local offset
    offset="$(squashfs_offset "$PLUGIN_APPIMAGE")" || offset=""
    if [[ -n "$offset" ]]; then
      rm -rf "$TOOL_DIR/squashfs-root"
      if "$unsquashfs_bin" -o "$offset" -d "$TOOL_DIR/squashfs-root" \
          "$PLUGIN_APPIMAGE" >/dev/null 2>&1; then
        return 0
      fi
    fi
  fi
  (
    cd "$TOOL_DIR"
    APPIMAGE_EXTRACT_AND_RUN=1 "$PLUGIN_APPIMAGE" --appimage-extract >/dev/null 2>&1
  )
}

run_logged_step "Extracting appimagetool" "$LOG_DIR/extract.log" extract_appimagetool \
  || die "could not extract appimagetool"
TOOL_PREFIX="$TOOL_DIR/squashfs-root/appimagetool-prefix"
[[ -x "$TOOL_PREFIX/AppRun" ]] || die "appimagetool-prefix missing after extraction"

mkdir -p "$(dirname "$OUT")"
APPIMAGE_TMP="/tmp/rdesk-appimage-tmp.AppImage"
run_logged_step "Creating AppImage" "$LOG_DIR/appimagetool.log" \
  env ARCH="${ARCH:-x86_64}" "$TOOL_PREFIX/AppRun" --runtime-file "$RUNTIME" \
  "$APPDIR" "$APPIMAGE_TMP" \
  || die "appimagetool failed"
cp -f "$APPIMAGE_TMP" "$OUT"
chmod +x "$OUT"
log "Built $OUT"
sha256sum "$OUT"
copy_to_brian_laptop "$OUT"
