# SPDX-License-Identifier: MIT-0
#
# The system `nix run github:WitteShadovv/flatnix#demo-vm` boots: the
# template's system (../../templates/default/configuration.nix) plus a
# second app, a fake secret, and a session that logs in and starts by
# itself. A QEMU window opens with sway and a terminal that lists what to
# try. The terminal is not sandboxed; the apps are:
#
#   GNOME Calculator   org.gnome.Calculator   Flathub grants it no files
#   GNOME Text Editor  org.gnome.TextEditor   Flathub grants it the whole
#                                             host (filesystems=host)
#
# ~/.ssh/id_ed25519 holds a fake key, so that each app's view of it can be
# compared: Calculator does not see it, Text Editor does (flatnix applies
# Flathub's grant as Flatpak does, and the report flags the app).
#
# The VM's disk is a temporary copy-on-write file in $TMPDIR, deleted when
# the VM stops (not after a kill -9 or a crash of the host). The VM reads
# the host's Nix store, read-only, as `nixos-rebuild build-vm` does; on the
# host only the store gains the system and QEMU (`nix-collect-garbage`
# frees them: nix run leaves no GC root). No ports are forwarded to the host.
#
# Not a configuration for a real machine: the password is public, and the
# session logs in without one. To make it yours, start from the template
# (`nix flake init -t github:WitteShadovv/flatnix`, docs/faq.md
# "How do I start a new system with flatnix?").
#
# What it takes, on x86_64 or aarch64 Linux with Nix (not macOS):
# - flakes: without them in your nix.conf, run
#     nix --extra-experimental-features 'nix-command flakes' run github:WitteShadovv/flatnix#demo-vm
# - a graphical session to show the QEMU window in (QEMU's own window;
#   nothing is installed on the host).
# - KVM (/dev/kvm, and your user in the `kvm` group): the VM is at the
#   login in under a minute. Without KVM it runs emulated: minutes to
#   boot, and the apps are slow.
# - 4 GB of RAM for the VM, and 2 cores.
# - Up to 4.5 GB in the Nix store (less of it new if you run NixOS): a
#   NixOS system with sway, the two apps, flatnix and QEMU, nearly all of
#   it from cache.nixos.org. flatnix's
#   launcher and seccomp filters come from flatnix.cachix.org only if your
#   Nix uses that cache (docs/configuration.md, "Binary cache"); otherwise
#   they are compiled on your machine first, a few minutes. The wrappers
#   of the apps are always built locally, in seconds.
# - The VM writes its changes to $TMPDIR (/tmp by default, which may be in
#   RAM): a few hundred MB for a short try.
#
# aarch64: CI builds it but boots only the x86_64 one.
{ lib, pkgs, ... }:
let
  # The commands are examples/README.md's, from one file: the vm-try VM test runs
  # them as they are printed here and checks the output they show.
  welcome = ''

    flatnix demo: every GUI app here runs in a Flatpak-equivalent sandbox,
    with the permissions its Flathub build declares. This terminal is not
    sandboxed (terminals never are).

      GNOME Calculator    org.gnome.Calculator   Flathub grants it no files
      GNOME Text Editor   org.gnome.TextEditor   Flathub grants it the host

    ~/.ssh/id_ed25519 holds a fake key, not a real one. Try (lines that
    start with "#   " are the output to expect):

    ${lib.removeSuffix "\n" (builtins.readFile ./commands.txt)}

    Keys: Alt is sway's modifier key here. Alt+Enter: a new terminal,
    Alt+d: the app launcher, Alt+Shift+q: close a window. Shift+PageUp
    scrolls this terminal back.
    The password of `demo` is "demo" (sudo works).

    Stop the VM: sudo poweroff, or close the QEMU window. Its disk is
    thrown away.
  '';
  welcomeFile = pkgs.writeText "flatnix-demo-welcome.txt" welcome;
  # the first terminal of the session: the text above, then a shell
  welcomeTerminal = pkgs.writeShellScriptBin "flatnix-demo-welcome" ''
    cat ${welcomeFile}
    exec bash -i
  '';
in
{
  imports = [ ../../templates/default/configuration.nix ];

  environment.systemPackages = [
    # Sandboxed as org.gnome.TextEditor, with Flathub's host grant.
    pkgs.gnome-text-editor
    # not a GUI app: flatnix leaves it alone
    welcomeTerminal
  ];

  # No NixOS manual: its launcher (nixos-help) would be a third sandboxed
  # app in the report. NixOS's test framework leaves it out too, so the
  # vm-try test sees the report this VM shows.
  documentation.nixos.enable = false;

  users.users.demo.extraGroups = [ "wheel" ];
  users.motd = welcome;

  # Log in on tty1 and start sway, with Alt instead of the Super key (a
  # host desktop often keeps Super for itself) and the software renderer
  # (QEMU's display has no GPU sway can use).
  services.getty.autologinUser = "demo";
  programs.bash.loginShellInit = ''
    if [ "$(tty)" = /dev/tty1 ] && [ -z "''${WAYLAND_DISPLAY:-}" ]; then
      mkdir -p ~/.config/sway
      sed s/Mod4/Mod1/ /etc/sway/config > ~/.config/sway/config
      WLR_RENDERER=pixman WLR_NO_HARDWARE_CURSORS=1 sway
      echo "sway stopped. Type sway to start it again."
    fi
  '';
  environment.etc."sway/config.d/flatnix-demo.conf".text = ''
    exec foot --title "flatnix demo" flatnix-demo-welcome
  '';

  # A fake secret, for comparing what each sandbox sees. tmpfiles adds no
  # newline of its own, so the trailing `\n` (tmpfiles unescapes it) ends
  # the line: without it `cat` and the next `echo` share one line.
  systemd.tmpfiles.rules = [
    "d /home/demo/.ssh 0700 demo users -"
    "f /home/demo/.ssh/id_ed25519 0600 demo users - FAKE KEY of the flatnix demo, not a real secret\\n"
  ];

  virtualisation.vmVariant.virtualisation.qemu.options =
    # aarch64's `virt` machine has no display device of its own
    lib.optionals pkgs.stdenv.hostPlatform.isAarch64 [ "-device virtio-gpu-pci" ];
}
