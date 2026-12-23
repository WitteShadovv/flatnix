# SPDX-License-Identifier: MIT-0
#
# The Home Manager configuration of the flatnix template (flake.nix).
{ pkgs, ... }:
{
  home = {
    # Yours: the user name and home directory.
    username = "me";
    homeDirectory = "/home/me";
    stateVersion = "26.05";

    packages = [
      # Sandboxed as org.gnome.Calculator, with Flathub's permissions.
      pkgs.gnome-calculator
    ];
  };

  # Installs the home-manager command: later switches are
  # `home-manager switch --flake .#me`.
  programs.home-manager.enable = true;

  security.flatnix.enable = true;
}
