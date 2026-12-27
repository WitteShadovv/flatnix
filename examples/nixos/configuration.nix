# SPDX-License-Identifier: MIT-0
#
# flatnix on NixOS: a few GUI apps, sandboxed with Flathub's permissions.
#
# This is a NixOS module. Import it from your configuration (or copy its
# lines into your configuration.nix), with flatnix's module imported too:
# in a flake, `flatnix.nixosModules.default` (../flake/flake.nix shows
# where it goes).
#
# What it shows:
# - one option, `security.flatnix.enable`, sandboxes the GUI apps in
#   environment.systemPackages; you do not list them a second time;
# - each app gets the permissions of its Flathub entry, as `flatpak run`
#   applies them (apart from a few grants flatnix withholds or changes, such
#   as its X11 policy), so different apps get different sandboxes;
# - terminals and command-line tools stay unsandboxed (foot and htop
#   here), as do desktop shells, development editors and IDEs (vim, Emacs,
#   VS Code) and file managers (docs/configuration.md, "Built-in
#   excludes"). A GUI text editor such as GNOME Text Editor is sandboxed.
#
# The first rebuild may compile flatnix's launcher (Rust) for a few minutes;
# docs/configuration.md, "Binary cache", has the cache that avoids it for
# the nixpkgs revisions flatnix's CI builds.
#
# After `nixos-rebuild switch`, `flatnix report` lists what was sandboxed
# and how, and `flatnix info <appId> --show-permissions` prints what one
# app gets. Output with the nixpkgs and Flathub database this example was
# checked with (yours may differ as Flathub updates its entries):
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
#   $ flatnix info org.gnome.Loupe --show-permissions
#   [Context]
#   shared=ipc;
#   sockets=fallback-x11;wayland;
#   devices=dri;
#   filesystems=xdg-run/gvfsd;host;xdg-run/gvfs;
#
#   [Session Bus Policy]
#   org.gtk.vfs.*=talk
#
# In `flatnix report`, each sandboxed app has a line such as
# `org.gnome.Loupe  method=metainfo  source=flathub`: how flatnix found the
# app ID (here from the package's metainfo file) and where the permissions
# come from (docs/troubleshooting.md, "Reading the report").
#
# Loupe's Flathub entry grants `host`, the whole file system. flatnix applies
# it as Flatpak does, and the report marks the app
# `CHECK: not meaningfully sandboxed`. ../narrowing/configuration.nix takes
# such a grant away.
{ pkgs, ... }:
{
  security.flatnix.enable = true;

  # Sandboxed apps open and save files through xdg-desktop-portal: without
  # a portal, their file chooser cannot reach your files. GNOME and Plasma
  # enable one themselves: leave this block out there. This is the GTK
  # portal, for other desktops.
  xdg.portal = {
    enable = true;
    extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
    config.common.default = "*";
  };

  environment.systemPackages = [
    pkgs.gnome-calculator # sandboxed as org.gnome.Calculator
    pkgs.loupe # sandboxed as org.gnome.Loupe (keeps Flathub's host grant)
    pkgs.foot # a terminal: unsandboxed (built-in exclude)
    pkgs.htop # a terminal program: unsandboxed
  ];
}
