# SPDX-License-Identifier: LGPL-2.1-or-later
#
# The flatnix side of the parity experiment (parity.sh): nixpkgs packages that
# also exist on Flathub, wrapped with this checkout's wrapPackage. The
# attribute names are the Flathub app IDs the wrapper resolves them to.
#
#   nix build --impure -f tests/probe/parity.nix --argstr flake "path:$PWD" org.gnome.Calculator
{
  flake ? "path:${toString ../..}",
}:
let
  f = builtins.getFlake flake;
  system = builtins.currentSystem;
  pkgs = f.inputs.nixpkgs.legacyPackages.${system};
  wrap = package: f.lib.${system}.wrapPackage { inherit package; };
in
{
  # no home access, network, wayland/x11, dri
  "org.gnome.Calculator" = wrap pkgs.gnome-calculator;
  # xdg-run/gvfs, document portal for files
  "org.gnome.TextEditor" = wrap pkgs.gnome-text-editor;
  # network, xdg-download
  "de.haeckerfelix.Fragments" = wrap pkgs.fragments;
  # network, filesystem=host, devices=all, many bus names
  "org.videolan.VLC" = wrap pkgs.vlc;
  # the probe-hook launcher
  flatnix-run-probe = f.packages.${system}.flatnix-run-probe;
}
