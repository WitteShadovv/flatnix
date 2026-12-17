# SPDX-License-Identifier: GPL-3.0-or-later
#
# The fixed desktop-sized NixOS configuration that scripts/bench measures
# (docs/performance.md): a sway desktop with PipeWire, the GTK portal and 12
# graphical apps from the main toolkits (GTK 3, GTK 4/libadwaita, Qt 6,
# Gecko, Electron, VCL), plus a few terminal programs, with flatnix on or
# off. Nothing in the flake or its checks reads this file.
#
#   nix eval --impure --raw --expr '(import ./scripts/bench-desktop.nix {
#     flake = builtins.getFlake "git+file://$PWD"; enable = true;
#   }).config.system.build.toplevel.drvPath'
{
  flake,
  enable,
  system ? builtins.currentSystem,
}:
flake.inputs.nixpkgs.lib.nixosSystem {
  modules = [
    flake.nixosModules.default
    (
      { pkgs, ... }:
      {
        nixpkgs.hostPlatform = system;
        boot.loader.grub.enable = false;
        fileSystems."/" = {
          device = "/dev/disk/by-label/nixos";
          fsType = "ext4";
        };
        networking.hostName = "flatnix-bench";
        system.stateVersion = "26.05";

        programs.sway.enable = true;
        services.pipewire = {
          enable = true;
          pulse.enable = true;
        };
        xdg.portal = {
          enable = true;
          extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
          config.common.default = "gtk";
        };
        users.users.bench = {
          isNormalUser = true;
          uid = 1000;
        };

        environment.systemPackages = with pkgs; [
          # graphical: wrapped when flatnix is enabled
          firefox
          thunderbird
          libreoffice
          gimp
          inkscape
          evince
          gnome-calculator
          gnome-text-editor
          loupe
          celluloid
          keepassxc
          element-desktop
          # terminal programs: not wrapped
          git
          htop
          ripgrep
          vim
        ];

        security.flatnix.enable = enable;
      }
    )
  ];
}
