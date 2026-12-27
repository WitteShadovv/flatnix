# SPDX-License-Identifier: MIT-0
#
# A flake that uses flatnix as an input: a NixOS system and a standalone
# Home Manager configuration. To add flatnix to a flake you already have,
# you need the input (1), the NixOS module (2) or the Home Manager module
# (3) for standalone Home Manager, and `security.flatnix.enable = true;`.
#
# For a new system, `nix flake init -t github:WitteShadovv/flatnix` writes a
# complete one with a sample app that you can boot as a VM first
# (`nixos-rebuild build-vm`); `#home-manager` writes the standalone Home
# Manager one.
#
# Replace the parts marked "yours" with your own: the host name, the
# hardware configuration, the user name. As it is, this evaluates (flatnix's
# CI checks that it does) but does not describe a machine you can boot.
#
#   git add flake.nix   # in a git repository: a flake sees tracked files only
#   nix build .#nixosConfigurations.my-machine.config.system.build.flatnixReport
#   cat result/report.txt
#
# prints what flatnix would sandbox, and how, before you switch to it.
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # (1) the input. `follows` builds flatnix with your nixpkgs, so there is
    # one nixpkgs in your flake.lock. flatnix's own home-manager input is used
    # only by its tests: point it at yours (or at "" if you have none).
    flatnix = {
      url = "github:WitteShadovv/flatnix";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.home-manager.follows = "home-manager";
    };
  };

  outputs =
    {
      nixpkgs,
      home-manager,
      flatnix,
      ...
    }:
    {
      nixosConfigurations.my-machine = nixpkgs.lib.nixosSystem {
        modules = [
          # (2) the NixOS module
          flatnix.nixosModules.default
          (
            { pkgs, ... }:
            {
              # yours: the platform, the host name, and instead of the boot
              # loader and file system below (placeholders, which do not
              # boot), your own: imports = [ ./hardware-configuration.nix ];
              nixpkgs.hostPlatform = "x86_64-linux";
              networking.hostName = "my-machine";
              boot.loader.systemd-boot.enable = true;
              fileSystems."/" = {
                device = "/dev/disk/by-label/nixos";
                fsType = "ext4";
              };
              # the release first installed with; never change it later
              system.stateVersion = "26.11";

              security.flatnix.enable = true;
              xdg.portal = {
                enable = true;
                extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
                config.common.default = "*";
              };
              environment.systemPackages = [ pkgs.gnome-calculator ];
            }
          )
        ];
      };

      # Standalone Home Manager (on NixOS or another distribution). With Home
      # Manager as a NixOS module instead, nothing more is needed: flatnix
      # adds its Home Manager module for every user.
      homeConfigurations.me = home-manager.lib.homeManagerConfiguration {
        pkgs = nixpkgs.legacyPackages.x86_64-linux; # yours: the platform
        modules = [
          # (3) the Home Manager module
          flatnix.homeManagerModules.default
          (
            { pkgs, ... }:
            {
              home = {
                # yours
                username = "me";
                homeDirectory = "/home/me";
                # the release first used here; never change it later
                stateVersion = "26.11";

                packages = [ pkgs.gnome-calculator ];
              };
              security.flatnix.enable = true;
            }
          )
        ];
      };
    };
}
