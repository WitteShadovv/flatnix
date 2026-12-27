# SPDX-License-Identifier: MIT-0
#
# The Home Manager configuration of the flatnix template (flake.nix).
{ pkgs, ... }:
{
  home = {
    # Yours: the user name and home directory.
    username = "me";
    homeDirectory = "/home/me";
    # The Home Manager release you first used here: 26.11 is the latest
    # release CI tests. Set it once and never change it later; it is not
    # the version you run (nixpkgs in flake.nix sets that).
    stateVersion = "26.11";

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
