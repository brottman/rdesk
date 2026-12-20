{
  lib,
  buildNpmPackage,
  rustPlatform,
  pkg-config,
  makeWrapper,
  wrapGAppsHook3,
  gtk3,
  webkitgtk_4_1,
  libsoup_3,
  librsvg,
  openssl,
  libayatana-appindicator,
  ffmpeg,
  # Optional relay preconfigured at build time so users never paste it into
  # Settings. Both must be set to take effect; empty leaves the relay off.
  relayUrl ? "",
  relaySecret ? "",
}:

let
  # Keep the Nix package version in lockstep with the app manifest: the update
  # folder compares file names, and npm rejects a mismatched package version.
  version = (lib.importJSON ../package.json).version;

  # The frontend is built once and embedded by Tauri's build script. Excluding
  # build outputs and VCS metadata keeps the store path small and deterministic.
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
        "binaries"
      ]);
  };

  frontend = buildNpmPackage {
    pname = "rdesk-frontend";
    inherit version src;
    npmDepsHash = "sha256-YakfEgJGAOSxvw+JbUVkaNSea35vcOlrVwTJ5PWtzsY=";
    npmBuildScript = "build";
    installPhase = ''
      runHook preInstall
      mkdir -p $out
      cp -r dist/. $out/
      runHook postInstall
    '';
  };
in
rustPlatform.buildRustPackage {
  pname = "rdesk";
  inherit version src;

  cargoRoot = "src-tauri";
  buildAndTestSubdir = "src-tauri";
  cargoLock.lockFile = ../src-tauri/Cargo.lock;

  # Read by `option_env!` in `rdesk-core` and baked into the binary.
  env = {
    RDESK_RELAY_URL = relayUrl;
    RDESK_RELAY_SECRET = relaySecret;
  };

  nativeBuildInputs = [
    pkg-config
    makeWrapper
    wrapGAppsHook3
  ];

  buildInputs = [
    gtk3
    webkitgtk_4_1
    libsoup_3
    librsvg
    openssl
    # The tray icon dlopens libayatana-appindicator at runtime (tray-icon
    # crate); without it in the wrapper's library path the app panics on
    # startup on systems that don't have it system-wide.
    libayatana-appindicator
  ];

  # Tauri's build script embeds `../dist` relative to src-tauri. The local
  # release build uses the same layout, so place the prebuilt frontend there.
  postPatch = ''
    mkdir -p dist
    cp -r ${frontend}/. dist/
  '';

  # `tauri` treats a build without this feature as `tauri dev` and uses the dev
  # URL instead of embedding the frontend. The Tauri CLI adds it for release
  # builds; a plain `cargo build` in Nix must ask for it explicitly.
  buildFeatures = [ "custom-protocol" ];

  # The unit tests cover the cross-platform protocol and crypto layers; the
  # capture/input paths need a live desktop and are exercised separately.
  doCheck = false;

  postInstall = ''
    install -Dm644 ${../app-icon.png} $out/share/icons/hicolor/1024x1024/apps/rdesk.png
    install -Dm644 ${../src-tauri/icons/128x128.png} $out/share/icons/hicolor/128x128/apps/rdesk.png
    install -Dm644 ${./rdesk.desktop} $out/share/applications/rdesk.desktop
    install -Dm644 ${./linux/rdesk-host.service} $out/lib/systemd/system/rdesk-host.service
    sed -i "s|@out@|$out|g" $out/lib/systemd/system/rdesk-host.service
  '';

  # The tray icon dlopens libayatana-appindicator at runtime and it is in
  # neither the binary's RUNPATH nor the GApps wrapper's environment, so put
  # it on LD_LIBRARY_PATH explicitly (postFixup runs after GApps wrapping).
  # FFmpeg is on PATH for the Linux host's hardware H.264 encoder pipe.
  postFixup = ''
    wrapProgram $out/bin/rdesk \
      --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [ libayatana-appindicator ]} \
      --prefix PATH : ${lib.makeBinPath [ ffmpeg ]}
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
