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

          config = lib.mkIf cfg.enable {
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
          };
        };
    };
}
