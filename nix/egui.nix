{
  lib,
  rustPlatform,
  makeWrapper,
  pkg-config,
  nasm,
  alsa-lib,
  libxkbcommon,
  xkeyboard-config,
  wayland,
  libGL,
  mesa,
  vulkan-loader,
  libX11,
  libXcursor,
  libXrandr,
  libXi,
  fontconfig,
  freetype,
  dbus,
  ffmpeg,
}:

let
  version = (lib.importJSON ../package.json).version;
  runtimeLibs = [
    alsa-lib
    libxkbcommon
    wayland
    libGL
    mesa
    vulkan-loader
    libX11
    libXcursor
    libXrandr
    libXi
    fontconfig
    freetype
    dbus
  ];
in
rustPlatform.buildRustPackage {
  pname = "rdesk-egui";
  inherit version;

  src = lib.cleanSourceWith {
    src = ../.;
    filter =
      path: _type:
      let
        base = baseNameOf path;
      in
      !(builtins.elem base [
        ".git"
        ".opencode"
        "node_modules"
        "dist"
        "target"
        "result"
        "binaries"
      ]);
  };

  cargoRoot = "src-tauri";
  buildAndTestSubdir = "src-tauri";
  cargoLock.lockFile = ../src-tauri/Cargo.lock;
  cargoBuildFlags = [ "-p" "rdesk-egui" ];
  cargoTestFlags = [ "-p" "rdesk-egui" ];
  doCheck = false;

  nativeBuildInputs = [
    pkg-config
    makeWrapper
    nasm
  ];

  buildInputs = runtimeLibs;

  installPhase = ''
    runHook preInstall
    bin="$(find /build -maxdepth 6 -type f -name rdesk-egui -perm -u+x 2>/dev/null | head -n1 || true)"
    if [ -z "$bin" ]; then
      echo "rdesk-egui binary not found; candidates:" >&2
      find /build -maxdepth 6 -type f -name 'rdesk-egui*' >&2 || true
      exit 1
    fi
    install -Dm755 "$bin" "$out/bin/rdesk-egui"
    runHook postInstall
  '';

  postInstall = ''
    install -Dm644 ${../app-icon.png} $out/share/icons/hicolor/1024x1024/apps/rdesk.png
    install -Dm644 "${../src-tauri/icons}/128x128@2x.png" $out/share/icons/hicolor/256x256/apps/rdesk.png
    install -Dm644 ${../src-tauri/icons/128x128.png} $out/share/icons/hicolor/128x128/apps/rdesk.png
    install -Dm644 ${../src-tauri/icons/64x64.png} $out/share/icons/hicolor/64x64/apps/rdesk.png
    install -Dm644 ${../src-tauri/icons/32x32.png} $out/share/icons/hicolor/32x32/apps/rdesk.png
    install -Dm644 ${./rdesk-egui.desktop} $out/share/applications/rdesk-egui.desktop
    install -Dm644 ${./linux/rdesk-egui-host.service} $out/lib/systemd/system/rdesk-egui-host.service
    sed -i "s|@out@|$out|g" $out/lib/systemd/system/rdesk-egui-host.service
  '';

  postFixup = ''
    wrapProgram "$out/bin/rdesk-egui" \
      --set XKB_CONFIG_ROOT "${xkeyboard-config}/share/X11/xkb" \
      --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}" \
      --prefix PATH : "${lib.makeBinPath [ ffmpeg ]}"
  '';

  meta = with lib; {
    description = "rDesk native egui rewrite (pure Rust, no webview)";
    homepage = "https://github.com/brottman/rdesk";
    license = licenses.unfreeRedistributable;
    maintainers = [ ];
    platforms = platforms.linux;
    mainProgram = "rdesk-egui";
  };
}
