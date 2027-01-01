# SPDX-License-Identifier: MIT-0
#
# flatnix for one browser: only the apps listed below are sandboxed, every
# other package stays the same as without flatnix (docs/configuration.md,
# "Sandbox only some apps").
#
# This is a NixOS module. Import it from your configuration, with flatnix's
# module imported too: in a flake, `flatnix.nixosModules.default`
# (../flake/flake.nix shows where it goes).
#
# After `nixos-rebuild switch`, `flatnix report` shows the browser and how
# many packages were left alone. Its settings start empty in the sandbox:
# `flatnix-migrate` copies your old ones (docs/configuration.md, "Moving
# existing app data").
{ pkgs, ... }:
{
  security.flatnix = {
    enable = true;
    onlyListedApps = true;
    # The package name, not the app ID. To sandbox another app, add a line.
    apps.firefox.enable = true;
  };

  # `programs.firefox.enable = true;` works too.
  environment.systemPackages = [
    pkgs.firefox # sandboxed as org.mozilla.firefox
    pkgs.gnome-calculator # not listed: unsandboxed
  ];

  # Sandboxed apps open and save files through xdg-desktop-portal. GNOME and
  # Plasma enable it themselves: leave this block out there.
  xdg.portal = {
    enable = true;
    extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
    config.common.default = "*";
  };
}
