# SPDX-License-Identifier: MIT-0
#
# A NixOS system with flatnix: the GUI apps in environment.systemPackages
# run in Flatpak's bubblewrap sandbox with Flathub's permissions (terminals,
# editors, desktop components and the other built-in excludes stay
# unsandboxed).
#
#   nix flake init -t github:WitteShadovv/flatnix
#   nix build .#nixosConfigurations.flatnix-demo.config.system.build.vm
#   ./result/bin/run-flatnix-demo-vm
#
# Log in on the VM's console as `demo` (password `demo`) and type `sway`.
# In sway, Super+Enter opens a terminal (foot, which stays unsandboxed);
# run `gnome-calculator` there, the sandboxed sample app, and
# `flatnix report` to see what is sandboxed, and how. The same report
# without booting the VM:
#
#   nix build .#nixosConfigurations.flatnix-demo.config.system.build.flatnixReport
#   cat result/report.txt
#
# For a real machine, replace the file systems and the boot loader in
# configuration.nix with your hardware configuration. The binary cache in
# configuration.nix takes effect from the second rebuild; for the first,
# pass it on the command line as root (docs/configuration.md, "Binary
# cache"):
#
#   sudo nixos-rebuild switch --flake .#flatnix-demo \
#     --option extra-substituters https://flatnix.cachix.org \
#     --option extra-trusted-public-keys flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988=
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
