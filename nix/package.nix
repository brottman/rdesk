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
  # Optional relay preconfigured at build time so users never paste it into
  # Settings. Both must be set to take effect; empty leaves the relay off.
  relayUrl ? "",
  relaySecret ? "",
}:

let
  version = (lib.importJSON ../package.json).version;
  # Store paths cannot contain "@", so give the 2x icon a valid store name.
  icon256 = builtins.path {
    path = ../icons + "/128x128@2x.png";
    name = "rdesk-128x128-2x.png";
  };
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
  pname = "rdesk";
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
        "target"
        "result"
        "artifacts"
      ]);
  };

  cargoLock.lockFile = ../Cargo.lock;
  cargoBuildFlags = [ "-p" "rdesk" ];
  cargoTestFlags = [ "-p" "rdesk" ];
  doCheck = false;

  # Read by `option_env!` in `rdesk-core` and baked into the binary.
  env = {
    RDESK_RELAY_URL = relayUrl;
    RDESK_RELAY_SECRET = relaySecret;
  };

  nativeBuildInputs = [
    pkg-config
    makeWrapper
    nasm
  ];

  buildInputs = runtimeLibs;

  installPhase = ''
    runHook preInstall
    bin="$(find /build -maxdepth 6 -type f -name rdesk -perm -u+x 2>/dev/null | head -n1 || true)"
    if [ -z "$bin" ]; then
      echo "rdesk binary not found; candidates:" >&2
      find /build -maxdepth 6 -type f -name 'rdesk*' >&2 || true
      exit 1
    fi
    install -Dm755 "$bin" "$out/bin/rdesk"
    runHook postInstall
  '';

  postInstall = ''
    install -Dm644 ${../app-icon.png} $out/share/icons/hicolor/1024x1024/apps/rdesk.png
    install -Dm644 ${icon256} $out/share/icons/hicolor/256x256/apps/rdesk.png
    install -Dm644 ${../icons/128x128.png} $out/share/icons/hicolor/128x128/apps/rdesk.png
    install -Dm644 ${../icons/64x64.png} $out/share/icons/hicolor/64x64/apps/rdesk.png
    install -Dm644 ${../icons/32x32.png} $out/share/icons/hicolor/32x32/apps/rdesk.png
    install -Dm644 ${./rdesk.desktop} $out/share/applications/rdesk.desktop
    install -Dm644 ${./linux/rdesk-host.service} $out/lib/systemd/system/rdesk-host.service
    sed -i "s|@out@|$out|g" $out/lib/systemd/system/rdesk-host.service
  '';

  postFixup = ''
    wrapProgram "$out/bin/rdesk" \
      --set XKB_CONFIG_ROOT "${xkeyboard-config}/share/X11/xkb" \
      --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}" \
      --prefix PATH : "${lib.makeBinPath [ ffmpeg ]}"
  '';

  meta = with lib; {
    description = "RustDesk-inspired remote desktop with LAN and self-hosted relay support";
    homepage = "https://github.com/brottman/rdesk";
    license = licenses.unfreeRedistributable;
    maintainers = [ ];
    platforms = platforms.linux;
    mainProgram = "rdesk";
  };
}
