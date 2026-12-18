#!/usr/bin/env bash
# Build rDesk as a standalone AppImage.
#
#   npm run build:appimage          # Tauri app -> ~/rDesk.AppImage
#   npm run build:egui-appimage     # egui app  -> ~/rDesk-egui.AppImage
#   scripts/build-appimage.sh [--tauri|--egui] [--out /path/to/rDesk.AppImage]
#
# On NixOS the script re-execs itself inside `nix develop`, then builds the
# selected binary and uses linuxdeploy/appimagetool to assemble the AppImage
# without relying on Tauri's NixOS-broken plugin discovery.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

log() { printf '%s\n' "$*" >&2; }
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

APP="tauri"
OUT=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --tauri)
      APP="tauri"
      shift
      ;;
    --egui)
      APP="egui"
      shift
      ;;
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

if [[ "$APP" == "egui" ]]; then
  BIN_NAME="rdesk-egui"
  APPDIR_NAME="rDesk-egui.AppDir"
  DEFAULT_OUT="$HOME/rDesk-egui.AppImage"
else
  BIN_NAME="rdesk"
  APPDIR_NAME="rDesk.AppDir"
  DEFAULT_OUT="$HOME/rDesk.AppImage"
fi
if [[ -z "$OUT" ]]; then
  OUT="${RDESK_APPIMAGE_OUT:-$DEFAULT_OUT}"
fi

# On NixOS the plain shell has no pkg-config/GTK development headers. Re-enter
# the project's Nix dev shell, which provides them.
if ! command -v pkg-config >/dev/null 2>&1; then
  if command -v nix >/dev/null 2>&1; then
    log "Entering Nix dev shell..."
    exec nix develop --command bash "$ROOT_DIR/scripts/build-appimage.sh" --"$APP" --out "$OUT"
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
RUNTIME="$TOOLS/runtime-x86_64"
download "https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-07333c6/linuxdeploy-x86_64.AppImage" "$LINUXDEPLOY"
download "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-x86_64.AppImage" "$PLUGIN_APPIMAGE"
if [[ ! -s "$RUNTIME" ]]; then
  log "Downloading AppImage runtime..."
  runtime_tmp="${RUNTIME}.tmp.$$"
  runtime_url="https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64"
  ok=0
  for attempt in 1 2 3 4 5; do
    if command -v curl >/dev/null 2>&1; then
      curl -fsSL --retry 2 -o "$runtime_tmp" "$runtime_url" && ok=1 && break
    elif command -v wget >/dev/null 2>&1; then
      wget -q -O "$runtime_tmp" "$runtime_url" && ok=1 && break
    fi
    sleep 2
  done
  [[ $ok -eq 1 && -s "$runtime_tmp" ]] || die "could not download the AppImage runtime"
  mv -f "$runtime_tmp" "$RUNTIME"
fi

# appimagetool shells out to `file`. NixOS dev shells don't carry it by default.
if ! command -v file >/dev/null 2>&1 && command -v nix >/dev/null 2>&1; then
  file_bin="$(nix build --no-link --print-out-paths nixpkgs#file 2>/dev/null | tail -n1)"
  if [[ -x "$file_bin/bin/file" ]]; then
    export PATH="$file_bin/bin:$PATH"
  fi
fi

if [[ "$APP" == "egui" ]]; then
  log "Building rDesk egui..."
  cargo build --release --manifest-path src-tauri/Cargo.toml -p rdesk-egui
else
  log "Building rDesk..."
  npm run tauri build -- --no-bundle
fi

BIN="$ROOT_DIR/src-tauri/target/release/$BIN_NAME"
[[ -x "$BIN" ]] || die "built binary not found at $BIN"

# libayatana-appindicator is loaded with dlopen by the Tauri tray, so
# linuxdeploy won't see it. The egui app has no tray icon.
APPINDICATOR_LIB=""
if [[ "$APP" == "tauri" ]]; then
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
fi

APPDIR="$ROOT_DIR/src-tauri/target/release/bundle/appimage/$APPDIR_NAME"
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

cp "$BIN" "$APPDIR/usr/bin/$BIN_NAME"
chmod 755 "$APPDIR/usr/bin/$BIN_NAME"
if [[ "$APP" == "egui" ]]; then
  cat > "$APPDIR/usr/share/applications/rdesk-egui.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=rDesk (egui)
GenericName=Remote Desktop
Comment=Connect to and control another rDesk machine
Exec=rdesk-egui
Icon=rdesk
Terminal=false
Categories=Network;RemoteAccess;
Keywords=remote;desktop;rdp;vnc;screen;
StartupNotify=true
StartupWMClass=rdesk-egui
DESKTOP
  ln -s usr/share/applications/rdesk-egui.desktop "$APPDIR/rdesk-egui.desktop"
else
  cp "$ROOT_DIR/nix/rdesk.desktop" "$APPDIR/usr/share/applications/rdesk.desktop"
  ln -s usr/share/applications/rdesk.desktop "$APPDIR/rdesk.desktop"
fi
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
if [[ -z "$XKB_SOURCE" || ! -d "$XKB_SOURCE" ]]; then
  for candidate in /usr/share/X11/xkb /usr/local/share/X11/xkb; do
    if [[ -d "$candidate" ]]; then
      XKB_SOURCE="$candidate"
      break
    fi
  done
fi
if [[ -n "$XKB_SOURCE" && -d "$XKB_SOURCE" ]]; then
  mkdir -p "$APPDIR/usr/share/X11/xkb"
  cp -rL --no-preserve=mode,ownership "$XKB_SOURCE/." "$APPDIR/usr/share/X11/xkb/"
  chmod -R u+w "$APPDIR/usr/share/X11/xkb" 2>/dev/null || true
else
  log "Warning: XKB rules were not found; keyboard input may be unavailable."
fi

cat > "$APPDIR/AppRun" <<APPRUN
#!/bin/sh
HERE="\$(dirname "\$(readlink -f "\$0")")"
export PATH="\$HERE/usr/bin:\$PATH"
export LD_LIBRARY_PATH="\$HERE/usr/lib\${LD_LIBRARY_PATH:+:\$LD_LIBRARY_PATH}"
if [ -d "\$HERE/usr/share/X11/xkb" ]; then
  export XKB_CONFIG_ROOT="\$HERE/usr/share/X11/xkb"
fi
exec "\$HERE/usr/bin/$BIN_NAME" "\$@"
APPRUN
chmod 755 "$APPDIR/AppRun"

if [[ "$APP" == "tauri" ]]; then
  if [[ -n "$APPINDICATOR_LIB" ]]; then
    cp -L "$APPINDICATOR_LIB" "$APPDIR/usr/lib/libayatana-appindicator3.so.1"
    chmod 644 "$APPDIR/usr/lib/libayatana-appindicator3.so.1"
  else
    log "Warning: libayatana-appindicator3.so.1 not found; tray icon may be unavailable."
  fi
fi

# Deploy shared-library dependencies into the AppDir. Disable AppImage output
# here: we bundle with the patched embedded appimagetool below.
log "Deploying libraries with linuxdeploy..."
if ! APPIMAGE_EXTRACT_AND_RUN=1 "$LINUXDEPLOY" \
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

# WebKit and eframe/glutin dlopen libGL/libOpenGL for rendering. Pull them
# from the same libglvnd directory as the bundled libEGL/libGLX so the
# versions match.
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

# eframe/winit/glutin load X11, Wayland, XKB, and GL libraries with dlopen, so
# neither linuxdeploy nor `ldd` on the binary can see them. The Tauri build
# pulls most of these in through GTK; copy their full dependency closure here
# so the egui AppImage is self-contained too.
if [[ "$APP" == "egui" ]]; then
  find_library() {
    local name="$1" dir path
    if [[ -n "${LD_LIBRARY_PATH:-}" ]]; then
      IFS=':' read -ra dirs <<<"$LD_LIBRARY_PATH"
      for dir in "${dirs[@]}"; do
        if [[ -e "$dir/$name" ]]; then
          printf '%s\n' "$dir/$name"
          return 0
        fi
      done
    fi
    if command -v ldconfig >/dev/null 2>&1; then
      path="$(ldconfig -p 2>/dev/null | awk -v n="$name" '$1 == n { print $NF; exit }')"
      if [[ -n "$path" && -e "$path" ]]; then
        printf '%s\n' "$path"
        return 0
      fi
    fi
    for dir in /usr/lib/x86_64-linux-gnu /usr/lib64 /usr/lib /lib/x86_64-linux-gnu /lib64 /lib; do
      if [[ -e "$dir/$name" ]]; then
        printf '%s\n' "$dir/$name"
        return 0
      fi
    done
    return 1
  }

  copy_library_closure() {
    local queue=() arg path lib base dep
    for arg in "$@"; do
      if [[ -e "$arg" ]]; then
        path="$arg"
      elif ! path="$(find_library "$arg")"; then
        log "Warning: runtime library $arg not found; it will be loaded from the host if available."
        continue
      fi
      queue+=("$path")
    done
    local seen="|" index=0
    while [[ $index -lt ${#queue[@]} ]]; do
      lib="${queue[$index]}"
      index=$((index + 1))
      base="$(basename "$lib")"
      case "$seen" in
        *"|$base|"*) continue ;;
      esac
      seen="${seen}${base}|"
      if [[ ! -e "$APPDIR/usr/lib/$base" ]]; then
        cp -L "$lib" "$APPDIR/usr/lib/$base"
      fi
      while IFS= read -r dep; do
        [[ -f "$dep" ]] || continue
        case "$(basename "$dep")" in
          ld-linux* | libc.so* | libm.so* | libdl.so* | libpthread.so* | librt.so* | libresolv.so* | libutil.so*)
            continue
            ;;
        esac
        queue+=("$dep")
      done < <(ldd "$lib" 2>/dev/null | awk '{for (i = 1; i <= NF; i++) if ($i ~ /^\//) { print $i; break }}')
    done
  }

  copy_library_closure \
    libX11.so.6 \
    libX11-xcb.so.1 \
    libXcursor.so.1 \
    libXrandr.so.2 \
    libXi.so.6 \
    libXext.so.6 \
    libXfixes.so.3 \
    libXrender.so.1 \
    libxcb.so.1 \
    libxkbcommon.so.0 \
    libxkbcommon-x11.so.0 \
    libwayland-client.so.0 \
    libwayland-cursor.so.0 \
    libwayland-egl.so.1 \
    libEGL.so.1 \
    libGL.so.1 \
    libGLX.so.0 \
    libGLdispatch.so.0 \
    libOpenGL.so.0 \
    libGLESv1_CM.so.1 \
    libGLESv2.so.2 \
    libfontconfig.so.1 \
    libfreetype.so.6 \
    libdbus-1.so.3 \
    libasound.so.2
fi

TOOL_DIR="$(mktemp -d /tmp/rdesk-appimagetool.XXXXXX)"
APPIMAGE_TMP="/tmp/rdesk-${APP}-appimage-tmp.AppImage"
trap 'rm -rf "$TOOL_DIR" "$APPIMAGE_TMP"' EXIT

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

log "Extracting appimagetool..."
extract_appimagetool || die "could not extract appimagetool"
TOOL_PREFIX="$TOOL_DIR/squashfs-root/appimagetool-prefix"
[[ -x "$TOOL_PREFIX/AppRun" ]] || die "appimagetool-prefix missing after extraction"

mkdir -p "$(dirname "$OUT")"
log "Creating AppImage..."
ARCH="${ARCH:-x86_64}" "$TOOL_PREFIX/AppRun" --runtime-file "$RUNTIME" "$APPDIR" "$APPIMAGE_TMP" >/dev/null
cp -f "$APPIMAGE_TMP" "$OUT"
chmod +x "$OUT"
log "Built $OUT"
sha256sum "$OUT"
