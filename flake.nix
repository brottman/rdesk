{
  description = "rDesk — a RustDesk-inspired remote desktop built with Tauri";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f (import nixpkgs { inherit system; config.allowUnfree = true; }));
    in
    {
      packages = forAllSystems (pkgs: {
        default = pkgs.callPackage ./nix/package.nix { };
        rdesk = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
        rdesk-egui = pkgs.callPackage ./nix/egui.nix { };
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/rdesk";
        };
        rdesk-egui = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.rdesk-egui}/bin/rdesk-egui";
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            rustfmt
            clippy
            nodejs
            pkg-config
            gtk3
            webkitgtk_4_1
            libsoup_3
            librsvg
            openssl
            libxkbcommon
            wayland
            wayland-protocols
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
            xkeyboard-config
            alsa-lib
            ffmpeg
          ];
          shellHook = ''
            export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [
              pkgs.libxkbcommon
              pkgs.wayland
              pkgs.libGL
              pkgs.mesa
              pkgs.vulkan-loader
              pkgs.libX11
              pkgs.libXcursor
              pkgs.libXrandr
              pkgs.libXi
              pkgs.fontconfig
              pkgs.freetype
              pkgs.dbus
              pkgs.alsa-lib
            ]}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
            export XKB_CONFIG_ROOT="${pkgs.xkeyboard-config}/share/X11/xkb"
            echo "rDesk dev shell: npm install && npm run tauri dev (or npm run egui)"
          '';
        };
      });

      overlays.default = final: prev: {
        rdesk = final.callPackage ./nix/package.nix { };
      };

      nixosModules.default =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.programs.rdesk;
          hostCfg = config.services.rdesk-host;
        in
        {
          options.programs.rdesk = {
            enable = lib.mkEnableOption "rDesk remote desktop";
            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              description = "The rDesk package to install.";
            };
          };
          options.services.rdesk-host = {
            enable = lib.mkEnableOption "the rDesk Linux host system service (includes pre-login greeter capture)";
            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              description = "The rDesk package that provides the host daemon.";
            };
            binary = lib.mkOption {
              type = lib.types.str;
              default = "rdesk";
              example = "rdesk-egui";
              description = ''
                Executable name under the package's bin directory. Set to
                "rdesk-egui" together with the rdesk-egui package to run the
                pure-Rust egui host daemon.
              '';
            };
            configFile = lib.mkOption {
              type = lib.types.nullOr lib.types.path;
              default = null;
              description = ''
                Root-only JSON host config passed to the service. When null, the
                daemon creates /var/lib/rdesk/config.json on first start.
              '';
            };
            openFirewall = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Open the default rDesk host and discovery ports.";
            };
          };

          config = lib.mkMerge [
            (lib.mkIf cfg.enable {
              environment.systemPackages = [ cfg.package ];

              # rDesk injects pointer and keyboard input through uinput, which
              # works on both Wayland and X11. uaccess grants the active user
              # access to /dev/uinput without making the device world-writable.
              services.udev.extraRules = ''
                KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"
              '';
              boot.kernelModules = [ "uinput" ];

              # Default host and discovery ports. Change these in rDesk's
              # settings and open the matching ports if you customize them.
              networking.firewall.allowedTCPPorts = [ 47100 ];
              networking.firewall.allowedUDPPorts = [ 47101 ];
            })
            (lib.mkIf hostCfg.enable {
              environment.systemPackages = [ hostCfg.package ];
              systemd.services.rdesk-host = {
                description = "rDesk Linux host service";
                wantedBy = [ "multi-user.target" ];
                wants = [ "systemd-logind.service" ];
                after = [
                  "network-online.target"
                  "systemd-logind.service"
                  "display-manager.service"
                ];
                serviceConfig = {
                  Type = "simple";
                  ExecStart = "${hostCfg.package}/bin/${hostCfg.binary} --linux-daemon";
                  Restart = "on-failure";
                  RestartSec = 2;
                  StateDirectory = "rdesk";
                  StateDirectoryMode = "0700";
                  Environment = lib.optional (
                    hostCfg.configFile != null
                  ) "RDESK_CONFIG=${toString hostCfg.configFile}";
                };
              };
              services.udev.extraRules = ''
                KERNEL=="uinput", SUBSYSTEM=="misc", TAG+="uaccess", OPTIONS+="static_node=uinput"
              '';
              boot.kernelModules = [ "uinput" ];
              networking.firewall.allowedTCPPorts = lib.mkIf hostCfg.openFirewall [
                47100
              ];
              networking.firewall.allowedUDPPorts = lib.mkIf hostCfg.openFirewall [
                47101
              ];
            })
          ];
        };
    };
}
