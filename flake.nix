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
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/rdesk";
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
          ];
          shellHook = ''
            echo "rDesk dev shell: npm install && npm run tauri dev"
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
                  ExecStart = "${hostCfg.package}/bin/rdesk --linux-daemon";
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
