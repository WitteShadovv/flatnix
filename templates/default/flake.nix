# SPDX-License-Identifier: MIT-0
#
# A NixOS system with flatnix: the GUI apps in environment.systemPackages
# run in Flatpak's bubblewrap sandbox with Flathub's permissions (terminals,
# editors, desktop components and the other built-in excludes stay
# unsandboxed).
#
#   nix flake init -t github:WitteShadovv/flatnix
#   nixos-rebuild build-vm --flake .#flatnix-demo && ./result/bin/run-*-vm
#
# Log in as `demo` (password `demo`), start `sway`, then the sample app
# (gnome-calculator). What is sandboxed, and how:
#
#   nix build .#nixosConfigurations.flatnix-demo.config.system.build.flatnixReport
#   cat result/report.txt
#
# For a real machine, replace the file systems and the boot loader in
# configuration.nix with your hardware configuration.
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flatnix = {
      url = "github:WitteShadovv/flatnix";
      inputs.nixpkgs.follows = "nixpkgs";
      # Home Manager is only used by flatnix's own checks
      inputs.home-manager.follows = "";
    };
  };

  outputs =
    { nixpkgs, flatnix, ... }:
    {
      nixosConfigurations.flatnix-demo = nixpkgs.lib.nixosSystem {
        modules = [
          # The machine's platform: "aarch64-linux" on 64-bit ARM.
          { nixpkgs.hostPlatform = "x86_64-linux"; }
          flatnix.nixosModules.default
          ./configuration.nix
        ];
      };
    };
}
