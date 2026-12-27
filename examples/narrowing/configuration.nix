# SPDX-License-Identifier: MIT-0
#
# Narrowing one app's permissions: GNOME Text Editor without the whole
# file system.
#
# A NixOS module, used next to ../nixos/configuration.nix or on its own
# (flatnix's module must be imported, as there). The same
# `security.flatnix.apps` entries work in Home Manager.
#
# Flathub grants GNOME Text Editor `--filesystem=host`: every file the user
# can read and write, which the report marks
# `CHECK: not meaningfully sandboxed`. This entry revokes that grant and
# gives the app ~/Documents back, read-write.
#
# What it breaks:
# - the editor no longer sees files outside ~/Documents by path: a file
#   elsewhere that you name on its command line (`gnome-text-editor
#   ~/notes.txt` from a terminal) is not there inside the sandbox; the
#   launcher prints a hint naming the grant that would expose it;
# - files you pick in the editor's own Open and Save dialogs still work
#   anywhere: the dialog is xdg-desktop-portal's, outside the sandbox, and
#   hands the app only the file you chose (so the system needs a portal,
#   as in ../nixos/configuration.nix). Files opened from a file manager
#   ("Open With") work too: the app's desktop entry hands them over
#   through the document portal.
#
# Before (Flathub's entry) and after, from `flatnix info`, with the nixpkgs
# and Flathub database this example was checked with:
#
#   $ flatnix info org.gnome.TextEditor --show-permissions   # without this file
#   [Context]
#   shared=ipc;
#   sockets=fallback-x11;wayland;
#   devices=dri;
#   filesystems=xdg-run/gvfsd;host;xdg-run/gvfs;
#
#   [Session Bus Policy]
#   org.freedesktop.FileManager1=talk
#   org.gtk.vfs.*=talk
#
#   $ flatnix info org.gnome.TextEditor --show-permissions   # with it
#   [Context]
#   shared=ipc;
#   sockets=fallback-x11;wayland;
#   devices=dri;
#   filesystems=xdg-run/gvfsd;xdg-run/gvfs;xdg-documents;
#
#   [Session Bus Policy]
#   org.freedesktop.FileManager1=talk
#   org.gtk.vfs.*=talk
#
# The report then has no CHECK for the editor, but a NOTE: ~/Documents is
# writable, and unsandboxed programs that use files there read what the
# editor writes (docs/configuration.md, "Sharing data with unsandboxed
# programs"). `:ro` (`--filesystem=xdg-documents:ro`) avoids that, at the
# cost of saving there through the portal's Save dialog only.
#
# `flatnix permissions org.gnome.TextEditor --nix` prints an
# `apps.<name>.permissions` list to start from (with
# `security.flatnix.permissionOrigins = true`, `flatnix permissions` also
# says where each permission comes from). docs/configuration.md
# ("Narrowing broad grants") explains which names to revoke; the name must
# be the one the report gives (`--nofilesystem=host` does not revoke a
# separate `home` grant).
{ pkgs, ... }:
{
  security.flatnix.enable = true;

  environment.systemPackages = [ pkgs.gnome-text-editor ];

  # The key is the package name, as the report's first column shows it
  # without the version. An app-ID key ("org.gnome.TextEditor") works too,
  # but changing one rebuilds every app's wrapper, not just this one.
  security.flatnix.apps.gnome-text-editor.permissions = [
    "--nofilesystem=host" # revoke Flathub's whole-file-system grant
    "--filesystem=xdg-documents" # and give back ~/Documents
  ];
}
