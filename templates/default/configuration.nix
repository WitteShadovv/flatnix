# SPDX-License-Identifier: GPL-3.0-or-later
#
# The system of the flatnix template (flake.nix).
{ pkgs, ... }:
{
  system.stateVersion = "26.05";
  networking.hostName = "flatnix-demo";

  # Replace with your hardware configuration (build-vm ignores both).
  boot.loader.systemd-boot.enable = true;
  fileSystems."/" = {
    device = "/dev/disk/by-label/nixos";
    fsType = "ext4";
  };

  security.flatnix.enable = true;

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

  virtualisation.vmVariant.virtualisation = {
    memorySize = 4096;
    cores = 2;
  };
}
