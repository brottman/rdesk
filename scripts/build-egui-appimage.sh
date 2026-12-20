#!/usr/bin/env bash
# Build rDesk's egui app as an AppImage and copy it to ~/rDesk-egui.AppImage
# (on brian-laptop; from other hosts the result is also copied over SSH).
#
#   ./scripts/build-egui-appimage.sh
#   ./scripts/build-egui-appimage.sh [--skip-build] [--out /path/to/rDesk-egui.AppImage]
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

NAME="rdesk-egui"
BIN_NAME="rdesk-egui"
LOG_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/${NAME}"
EXEC_LINE="rdesk-egui"
OUT="${HOME}/rDesk-egui.AppImage"
SKIP_BUILD=0
RESULT_LINK="${ROOT_DIR}/result-egui"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out)
      [[ $# -ge 2 ]] || die "--out needs a path"
      OUT="$2"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    -h | --help)
      sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      die "unknown option: $1"
      ;;
  esac
done

if [[ $SKIP_BUILD -eq 0 ]]; then
  command -v nix >/dev/null 2>&1 || die "nix is required to build the egui package"
  if [[ -d "$ROOT_DIR/.git" ]] && command -v rsync >/dev/null 2>&1; then
    build_src="${XDG_CACHE_HOME:-$HOME/.cache}/rdesk-egui/build-src"
    mkdir -p "$build_src"
    list="${XDG_CACHE_HOME:-$HOME/.cache}/rdesk-egui/build-files"
    git -C "$ROOT_DIR" ls-files -z -co --exclude-standard \
      | while IFS= read -r -d '' file; do
          [ -e "$ROOT_DIR/$file" ] && printf '%s\0' "$file"
        done >"$list"
    rsync -a --delete --from0 --files-from="$list" "$ROOT_DIR"/ "$build_src"/
    flake_ref="path:$build_src"
  else
    flake_ref="path:$ROOT_DIR"
  fi
  run_logged_step "Building rDesk egui" "$LOG_DIR/build.log" \
    nix build "$flake_ref#rdesk-egui" --out-link "$RESULT_LINK" -L \
    || die "nix build failed"
fi

RESULT="$RESULT_LINK"
[[ -d "$RESULT/bin" ]] || die "no built result at $RESULT; run without --skip-build first."
[[ -e "$RESULT/bin/$BIN_NAME" ]] || die "missing binary $RESULT/bin/$BIN_NAME"

CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/appimage-tools"
mkdir -p "$CACHE/tools"
PLUGIN_APPIMAGE="$CACHE/tools/plugin-appimage.AppImage"
if [[ ! -s "$PLUGIN_APPIMAGE" ]]; then
  start_progress "Downloading appimagetool helper"
  url="https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-x86_64.AppImage"
  if command -v curl >/dev/null 2>&1; then
    if ! curl -fsSL --retry 3 -o "${PLUGIN_APPIMAGE}.tmp" "$url"; then
      finish_progress "Downloading appimagetool helper" 0
      die "could not download appimagetool helper"
    fi
  elif command -v wget >/dev/null 2>&1; then
    if ! wget -q -O "${PLUGIN_APPIMAGE}.tmp" "$url"; then
      finish_progress "Downloading appimagetool helper" 0
      die "could not download appimagetool helper"
    fi
  else
    finish_progress "Downloading appimagetool helper" 0
    die "curl or wget is required to download the appimagetool helper"
  fi
  chmod +x "${PLUGIN_APPIMAGE}.tmp"
  mv -f "${PLUGIN_APPIMAGE}.tmp" "$PLUGIN_APPIMAGE"
  finish_progress "Downloading appimagetool helper" 1
fi

# appimagetool calls `file`; provide it from Nix if the shell lacks it.
if ! command -v file >/dev/null 2>&1 && command -v nix >/dev/null 2>&1; then
  file_out="$(nix build --no-link --print-out-paths nixpkgs#file 2>/dev/null | tail -n1 || true)"
  if [[ -x "$file_out/bin/file" ]]; then
    export PATH="$file_out/bin:$PATH"
  fi
fi
command -v file >/dev/null 2>&1 || die "the file command is required by appimagetool"

APPDIR="${XDG_CACHE_HOME:-$HOME/.cache}/${NAME}/appimage-build/${NAME}.AppDir"
if [[ -d "$APPDIR" ]]; then
  chmod -R u+w "$APPDIR" 2>/dev/null || true
fi
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share"
cp -a "$RESULT/bin/." "$APPDIR/usr/bin/"
cp -a "$RESULT/share/." "$APPDIR/usr/share/"
chmod -R u+w "$APPDIR/usr"

# The Nix wrapper normally execs the hidden binary from its /nix/store path.
# Point it at the copy bundled in the AppDir instead.
sed -i -E \
  -e 's|exec -a "\$0" "/nix/store/[^"]*/bin/(\.[^"]+)"|exec -a "$0" "$(dirname "$0")/\1"|' \
  -e 's|exec "/nix/store/[^"]*/bin/(\.[^"]+)"|exec "$(dirname "$0")/\1"|' \
  "$APPDIR/usr/bin/$BIN_NAME"

DESKTOP="$APPDIR/usr/share/applications/$NAME.desktop"
[[ -f "$DESKTOP" ]] || die "desktop file missing: $DESKTOP"
sed -i -E "s|^Exec=.*|Exec=$EXEC_LINE|" "$DESKTOP"
ln -s "usr/share/applications/$NAME.desktop" "$APPDIR/$NAME.desktop"

ICON="$APPDIR/usr/share/icons/hicolor/1024x1024/apps/rdesk.png"
if [[ ! -f "$ICON" ]]; then
  ICON="$(find "$APPDIR/usr/share/icons" -type f -name 'rdesk.png' 2>/dev/null | sort | head -n1 || true)"
fi
if [[ -n "$ICON" && -f "$ICON" ]]; then
  cp "$ICON" "$APPDIR/rdesk.png"
  ln -s rdesk.png "$APPDIR/.DirIcon"
else
  log "Warning: app icon was not found in $RESULT/share/icons."
fi

cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
exec "$HERE/usr/bin/rdesk-egui" "$@"
APPRUN
chmod 755 "$APPDIR/AppRun"

TOOL_DIR="$(mktemp -d /tmp/${NAME}-appimagetool.XXXXXX)"
trap 'cleanup_spinner; rm -rf "$TOOL_DIR"' EXIT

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
run_logged_step "Creating AppImage" "$TOOL_DIR/appimagetool.log" \
  env ARCH="${ARCH:-x86_64}" "$TOOL_PREFIX/AppRun" "$APPDIR" "$TOOL_DIR/$NAME.AppImage" \
  || die "appimagetool failed"
cp -f "$TOOL_DIR/$NAME.AppImage" "$OUT"
chmod +x "$OUT"
log "Built $OUT"
sha256sum "$OUT"
copy_to_brian_laptop "$OUT"
