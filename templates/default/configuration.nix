# SPDX-License-Identifier: MIT-0
#
# The system of the flatnix template (flake.nix).
{ pkgs, ... }:
{
  # The NixOS release this system was first installed with: 26.11 is the
  # latest release CI tests. Set it once and never change it later; it is
  # not the version you run (nixpkgs in flake.nix sets that).
  system.stateVersion = "26.11";
  networking.hostName = "flatnix-demo";

  # Replace with your hardware configuration (build-vm ignores both).
  boot.loader.systemd-boot.enable = true;
  fileSystems."/" = {
    device = "/dev/disk/by-label/nixos";
    fsType = "ext4";
  };

  security.flatnix.enable = true;

  # flatnix's binary cache. It has the launcher only for the nixpkgs
  # revisions flatnix's CI builds; with another revision the launcher is
  # compiled locally (docs/configuration.md, "When the cache hits").
  nix.settings = {
    extra-substituters = [ "https://flatnix.cachix.org" ];
    extra-trusted-public-keys = [
      "flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988="
    ];
  };

  # Sandboxed apps open and save files through xdg-desktop-portal.
  xdg.portal = {
    enable = true;
    extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
    config.common.default = "*";
  };

  # A desktop for the VM; any desktop works.
  programs.sway.enable = true;

  environment.systemPackages = [
    # Sandboxed as org.gnome.Calculator, with Flathub's permissions.
    pkgs.gnome-calculator
  ];

  users.users.demo = {
    isNormalUser = true;
    # For the VM only: set a real password (or hashedPassword) on a real machine.
    initialPassword = "demo";
  };

  virtualisation.vmVariant = {
    virtualisation = {
      memorySize = 4096;
      cores = 2;
      # sway does not start on QEMU's default display device (-vga std)
      qemu.options = [
        "-vga none"
        "-device virtio-gpu-pci"
      ];
    };
    # and needs wlroots' software renderer in the VM, as NixOS's own sway
    # test sets it (nixos/tests/sway.nix)
    environment.variables.WLR_RENDERER = "pixman";
  };
}
