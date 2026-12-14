#!/usr/bin/env bash
# Build rDesk as a signed Android *release* APK and publish it to the home folder.
#
#   npm run build:apk                      # universal APK (runs on any device)
#   npm run build:apk -- --target aarch64  # one ABI: smaller, faster to build
#   npm run build:apk -- --install         # also `adb install -r` it afterwards
#
# The deliverable is always ~/rDesk-release.apk. Nothing else counts.
#
# rDesk is a viewer on Android: capture and input injection have no backend
# there, so the APK can connect to a Windows or Linux host but cannot host.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROJECT_NAME="rdesk"
APK_NAME="rDesk-release.apk"
APK_DIR="${SYSMGR_APK_DIR:-$HOME}"
APK_DEST="$APK_DIR/$APK_NAME"
ANDROID_DIR="$ROOT_DIR/src-tauri/gen/android"
KEY_DIR="${RDESK_KEY_DIR:-$HOME/.android-keys}"
KEYSTORE="$KEY_DIR/rdesk-release.jks"
KEY_PROPS="$KEY_DIR/rdesk-keystore.properties"

INSTALL=0
BUILD_ARGS=()
for arg in "$@"; do
  case "$arg" in
    --install) INSTALL=1 ;;
    *) BUILD_ARGS+=("$arg") ;;
  esac
done

log() { printf '%s\n' "$*" >&2; }
die() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

# --- Java -----------------------------------------------------------------
if [[ -z "${JAVA_HOME:-}" || ! -x "${JAVA_HOME:-}/bin/java" ]]; then
  command -v java >/dev/null 2>&1 || die "java not found; install a JDK 17+."
  JAVA_HOME="$(dirname "$(dirname "$(readlink -f "$(command -v java)")")")"
fi
export JAVA_HOME
[[ -x "$JAVA_HOME/bin/java" ]] || die "JAVA_HOME ($JAVA_HOME) has no bin/java."

# --- Android SDK / NDK ----------------------------------------------------
# Pick a build-tools that really works: some SDK prefixes here are Nix store
# symlinks and can leave a dangling version directory behind.
find_build_tools() {
  local sdk="$1" dir
  for dir in $(ls -d "$sdk/build-tools/"*/ 2>/dev/null | sort -Vr); do
    if [[ -x "$dir/zipalign" && -f "$dir/lib/apksigner.jar" ]]; then
      printf '%s\n' "${dir%/}"
      return 0
    fi
  done
  return 1
}

sdk_is_usable() {
  [[ -d "$1/platforms" && -d "$1/platform-tools" ]] || return 1
  find_build_tools "$1" >/dev/null
}

if [[ -z "${ANDROID_HOME:-}" ]] || ! sdk_is_usable "$ANDROID_HOME"; then
  for candidate in "$HOME/.android-sdk" "$HOME/Android/Sdk"; do
    if sdk_is_usable "$candidate"; then ANDROID_HOME="$candidate"; break; fi
  done
fi
[[ -n "${ANDROID_HOME:-}" ]] || die "no usable Android SDK found (set ANDROID_HOME)."
export ANDROID_HOME
export ANDROID_SDK_ROOT="$ANDROID_HOME"
export PATH="$ANDROID_HOME/platform-tools:$PATH"

if [[ -z "${NDK_HOME:-}" ]]; then
  NDK_HOME="$(ls -d "$ANDROID_HOME/ndk/"* 2>/dev/null | sort -V | tail -n1 || true)"
fi
[[ -n "${NDK_HOME:-}" && -d "$NDK_HOME" ]] || die "Android NDK not found under $ANDROID_HOME/ndk."
export NDK_HOME
export ANDROID_NDK_HOME="$NDK_HOME"

BUILD_TOOLS="$(find_build_tools "$ANDROID_HOME")" \
  || die "no working Android build-tools in $ANDROID_HOME."
APKSIGNER_JAR="$BUILD_TOOLS/lib/apksigner.jar"

# --- Rust -----------------------------------------------------------------
# NixOS' cargo has no Android std, so prefer a rustup toolchain that does.
TOOLCHAIN_BIN="$HOME/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin"
if [[ -x "$TOOLCHAIN_BIN/rustc" ]]; then
  "$TOOLCHAIN_BIN/rustc" --print target-list 2>/dev/null | grep -qx 'aarch64-linux-android' \
    || die "rustup toolchain has no Android targets (rustup target add aarch64-linux-android)."
  export PATH="$TOOLCHAIN_BIN:$PATH"
fi
command -v cargo >/dev/null 2>&1 || die "cargo not found."

# --- Release keystore (outside the repo; never commit it) -----------------
# This key is what lets a new APK replace an installed one. Losing it means
# every copy already on a phone can never be updated, only reinstalled.
if [[ ! -f "$KEYSTORE" ]]; then
  mkdir -p "$KEY_DIR"
  PASS="$(head -c 32 /dev/urandom | base64 | tr -d '/+=' | head -c 28)"
  "$JAVA_HOME/bin/keytool" -genkeypair \
    -keystore "$KEYSTORE" -alias "$PROJECT_NAME" \
    -keyalg RSA -keysize 2048 -validity 10000 \
    -storepass "$PASS" -keypass "$PASS" \
    -dname "CN=rDesk, OU=Remote Desktop, O=rDesk, C=US" >/dev/null 2>&1 \
    || die "could not create release keystore at $KEYSTORE"
  ( umask 077; cat > "$KEY_PROPS" <<EOF
storeFile=$KEYSTORE
storePassword=$PASS
keyAlias=$PROJECT_NAME
keyPassword=$PASS
EOF
  )
  chmod 600 "$KEYSTORE" "$KEY_PROPS"
  log "Created release keystore: $KEYSTORE"
  log "Back it up: losing it means installed copies can never be updated."
fi

STORE_PASS="$(sed -n 's/^storePassword=//p' "$KEY_PROPS")"
KEY_ALIAS="$(sed -n 's/^keyAlias=//p' "$KEY_PROPS")"
KEY_PASS="$(sed -n 's/^keyPassword=//p' "$KEY_PROPS")"
[[ -n "$STORE_PASS" && -n "$KEY_ALIAS" ]] || die "incomplete $KEY_PROPS"

# --- Tauri CLI ------------------------------------------------------------
cd "$ROOT_DIR"
TAURI_JS="$ROOT_DIR/node_modules/@tauri-apps/cli/tauri.js"
[[ -f "$TAURI_JS" ]] || die "Tauri CLI missing; run 'npm install'."
tauri() { node "$TAURI_JS" "$@"; }
tauri --version >/dev/null 2>&1 || die "Tauri CLI does not run here; run 'npm install'."

if [[ ! -d "$ANDROID_DIR" ]]; then
  log "Initializing the Android project (src-tauri/gen/android)..."
  tauri android init --ci
fi

# Tauri generates app/tauri.properties once at init and does not refresh it on
# later builds, so a version bump in tauri.conf.json would otherwise leave the
# APK reporting an old version. Sync it on every build; versionCode uses the
# same major*1_000_000 + minor*1000 + patch formula Tauri starts with (3027
# for 0.3.27), which stays monotonic across version bumps and major releases.
APP_VERSION="$(node -p "require('./src-tauri/tauri.conf.json').version")"
IFS=. read -r V_MAJOR V_MINOR V_PATCH <<< "$APP_VERSION"
V_MAJOR=${V_MAJOR:-0}; V_MINOR=${V_MINOR:-0}; V_PATCH=${V_PATCH:-0}
VERSION_CODE=$((10#$V_MAJOR * 1000000 + 10#$V_MINOR * 1000 + 10#$V_PATCH))
TAURI_PROPS="$ANDROID_DIR/app/tauri.properties"
if [[ -f "$TAURI_PROPS" ]]; then
  log "Syncing Android version $APP_VERSION (versionCode $VERSION_CODE)..."
  cat > "$TAURI_PROPS" <<EOF
// THIS IS AN AUTOGENERATED FILE. DO NOT EDIT THIS FILE DIRECTLY.
tauri.android.versionName=$APP_VERSION
tauri.android.versionCode=$VERSION_CODE
EOF
fi

# Gradle's generated rust plugin shells out to `node tauri ...`, which only works
# when the Tauri CLI is installed globally; here it is a local node module. Point
# it at the absolute path of the local CLI script (Gradle runs it from src-tauri/,
# so a relative path does not resolve).
BUILD_TASK="$(find "$ANDROID_DIR/buildSrc" -name BuildTask.kt | head -n1)"
if [[ -n "$BUILD_TASK" ]]; then
  if ! grep -qF "listOf(\"$TAURI_JS\", \"android\", \"android-studio-script\")" "$BUILD_TASK"; then
    log "Patching $(basename "$BUILD_TASK") to use the local Tauri CLI..."
    sed -i -E \
      -e "s|val args = listOf\([^)]*\"android\", \"android-studio-script\"\)|val args = listOf(\"$TAURI_JS\", \"android\", \"android-studio-script\")|" \
      "$BUILD_TASK"
  fi
fi

# --- Allow the loopback viewer bridge -------------------------------------
# The viewer receives frames over a WebSocket on 127.0.0.1 (see `connect_peer`
# in commands.rs), which Android refuses without cleartext permission. Tauri's
# generated build.gradle.kts sets `usesCleartextTraffic=false` for release
# builds, so a release APK silently fails to connect. This runs after
# `android init`, so the edit survives a fresh checkout, and is idempotent.
GRADLE_APP="$ANDROID_DIR/app/build.gradle.kts"
if [[ -f "$GRADLE_APP" ]] && ! grep -q 'rDesk loopback bridge' "$GRADLE_APP"; then
  log "Allowing cleartext traffic for the 127.0.0.1 viewer bridge..."
  sed -i     's|        manifestPlaceholders\["usesCleartextTraffic"\] = "false"|        // rDesk loopback bridge: the viewer WebSocket is ws://127.0.0.1.\n        manifestPlaceholders["usesCleartextTraffic"] = "true"|'     "$GRADLE_APP"
  grep -q 'rDesk loopback bridge' "$GRADLE_APP" \
    || die "could not enable cleartext traffic in $GRADLE_APP"
fi

# --- Keep the UI out of the camera cutout ---------------------------------
# `enableEdgeToEdge()` (the default Tauri activity) draws the webview under the
# status bar and the camera cutout, and neither Tauri nor Wry consumes the
# window insets. The activity and the index.html viewport both live in generated
# files, so they are rewritten here on every build. See
# scripts/patch-android-activity.py.
log "Applying window insets for the camera cutout..."
python3 "$ROOT_DIR/scripts/patch-android-activity.py" "$ANDROID_DIR" \
  || die "could not patch the Android activity"

# `viewport-fit=cover` lives in index.html so `env(safe-area-inset-*)` resolve
# to the real gesture-bar height; the CSS relies on them.

# --- Build the release APK ------------------------------------------------
log "Building release APK..."
tauri android build --apk ${BUILD_ARGS[@]+"${BUILD_ARGS[@]}"}

APK_ROOT="$ANDROID_DIR/app/build/outputs/apk"
pick_apk() {
  local dir
  for dir in universal arm64 arm64-v8a armeabi-v7a x86_64 i686; do
    local found
    found="$(find "$APK_ROOT" -path "*/$dir/release/*" -name '*.apk' 2>/dev/null | head -n1)"
    if [[ -n "$found" ]]; then printf '%s\n' "$found"; return 0; fi
  done
  # Fallback: any release APK that Gradle just wrote.
  find "$APK_ROOT" -path '*/release/*' -name '*.apk' -newermt '-45 minutes' 2>/dev/null | sort | head -n1
}
APK_SRC="$(pick_apk)"
[[ -n "$APK_SRC" ]] || die "no release APK under $APK_ROOT."
log "Using $APK_SRC"

# --- Align and sign with the release key ---------------------------------
# apksigner replaces any existing v1/v2/v3 signature blocks, so a debug-signed
# Gradle output is safe to re-sign in place.
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

"$BUILD_TOOLS/zipalign" -p -f 4 "$APK_SRC" "$WORK_DIR/aligned.apk"

"$JAVA_HOME/bin/java" -jar "$APKSIGNER_JAR" sign \
  --ks "$KEYSTORE" --ks-key-alias "$KEY_ALIAS" \
  --ks-pass "pass:$STORE_PASS" --key-pass "pass:$KEY_PASS" \
  --out "$WORK_DIR/signed.apk" "$WORK_DIR/aligned.apk"
"$JAVA_HOME/bin/java" -jar "$APKSIGNER_JAR" verify --print-certs "$WORK_DIR/signed.apk" >/dev/null \
  || die "signed APK failed verification."

mkdir -p "$APK_DIR"
cp -f "$WORK_DIR/signed.apk" "$APK_DEST"

# Fail loudly if the published file is not a signed release APK, so a debug or
# unsigned artifact can never be handed over by accident.
if "$BUILD_TOOLS/aapt2" dump badging "$APK_DEST" 2>/dev/null | grep -q 'application-debuggable'; then
  rm -f "$APK_DEST"
  die "published APK is debuggable; expected a release build."
fi
"$JAVA_HOME/bin/java" -jar "$APKSIGNER_JAR" verify "$APK_DEST" >/dev/null \
  || { rm -f "$APK_DEST"; die "published APK does not verify."; }

log "Published $APK_DEST ($(du -h "$APK_DEST" | cut -f1))"

if [[ "$INSTALL" == "1" ]]; then
  adb install -r "$APK_DEST"
fi
