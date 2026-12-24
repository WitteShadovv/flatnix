# SPDX-License-Identifier: MIT-0
#
# Standalone Home Manager with flatnix: the GUI apps in home.packages run in
# Flatpak's bubblewrap sandbox with Flathub's permissions. For Home Manager
# as a NixOS module, use flatnix's NixOS module instead (the default
# template): it adds the Home Manager module for every user.
#
#   nix flake init -t github:WitteShadovv/flatnix#home-manager
#
# Set your user name and home directory in home.nix and the platform below,
# then (`git add` the files first if the directory is a git repository):
#
#   nix build .#homeConfigurations.me.config.home.flatnixReport
#   cat result/report.txt          # what flatnix would sandbox, and how
#   nix run home-manager -- switch --flake .#me
#
# After the switch, run gnome-calculator (the sample app), `flatnix report`,
# and `flatnix info org.gnome.Calculator --show-permissions`.
#
# The system needs an xdg-desktop-portal with a backend for your desktop
# (on NixOS, `xdg.portal`), and on another distribution unprivileged user
# namespaces, which Ubuntu 23.10 and later restrict; `flatnix doctor`
# checks both (docs/configuration.md, "Standalone Home Manager"). The
# commands need flakes (`nix-command flakes` in experimental-features). The
# first build may compile the launcher: docs/configuration.md, "Binary
# cache", has the cache that avoids it.
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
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
      homeConfigurations.me = home-manager.lib.homeManagerConfiguration {
        # The platform: "aarch64-linux" on 64-bit ARM (CI builds it but
        # starts no apps on it).
        pkgs = nixpkgs.legacyPackages.x86_64-linux;
        modules = [
          flatnix.homeManagerModules.default
          ./home.nix
        ];
      };
    };
}
