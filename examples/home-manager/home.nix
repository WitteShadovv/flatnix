# SPDX-License-Identifier: MIT-0
#
# flatnix in Home Manager: the GUI apps in home.packages, and a desktop entry
# of your own that starts one of them.
#
# A Home Manager module. With Home Manager as a NixOS module and flatnix's
# NixOS module imported, flatnix's Home Manager module is added for every
# user and inherits the NixOS settings: you only need the lines below (and
# not even `enable`, if NixOS sets it). With standalone Home Manager, import
# `flatnix.homeManagerModules.default` (../flake/flake.nix shows where; the
# `home-manager` template sets up the whole flake:
# `nix flake init -t github:WitteShadovv/flatnix#home-manager`).
#
# The system needs an xdg-desktop-portal (on NixOS, `xdg.portal` as in
# ../nixos/configuration.nix; GNOME and Plasma enable one), and on another
# distribution unprivileged user namespaces, which Ubuntu 23.10 and later
# restrict (docs/configuration.md, "Standalone Home Manager"). `flatnix
# doctor` checks both.
#
# What it shows:
# - `home.packages`: GNOME Calculator is sandboxed as org.gnome.Calculator
#   with Flathub's permissions;
# - `xdg.desktopEntries`: an entry you write that starts the app (by store
#   path, with arguments of its own) is trusted like the rest of your
#   configuration and runs as that app, in the same sandbox. flatnix
#   recognises it as yours only while the installed entry says what you
#   configured (its commands, Name, Icon): a package that only takes the
#   entry's name is not trusted as yours (docs/architecture.md 5.1.2).
#
# After `home-manager switch`, the entry is in your desktop's menu as
# "Calculator (advanced mode)", and:
#
#   $ flatnix info org.gnome.Calculator --show-permissions
#   [Context]
#   shared=ipc;network;
#   sockets=fallback-x11;wayland;
#   devices=dri;
#
#   [X-DConf]
#   migrate-path=/org/gnome/calculator/
#
# `flatnix report` lists both. Before switching, with standalone Home Manager
# in a flake (`<name>` under `homeConfigurations`):
#   nix build .#homeConfigurations.<name>.config.home.flatnixReport
#   cat result/report.txt
#
# The report's section for this file:
#
#   === Sandboxed ===
#   calculator-advanced.desktop              wrapped
#       org.gnome.Calculator                     method=metainfo    source=flathub provenance=unknown
#           launcher: Exec starts gnome-calculator-51.1/bin/gnome-calculator (org.gnome.Calculator, as
#             gnome-calculator-51.1); Exec: gnome-calculator-51.1/bin/gnome-calculator --mode=advanced;
#             entry of xdg.desktopEntries.calculator-advanced
#   gnome-calculator-51.1                    wrapped
#       org.gnome.Calculator                     method=metainfo    source=flathub provenance=unknown
{ pkgs, ... }:
{
  security.flatnix.enable = true;

  home.packages = [ pkgs.gnome-calculator ];

  xdg.desktopEntries.calculator-advanced = {
    name = "Calculator (advanced mode)";
    icon = "org.gnome.Calculator";
    exec = "${pkgs.gnome-calculator}/bin/gnome-calculator --mode=advanced";
  };
}
