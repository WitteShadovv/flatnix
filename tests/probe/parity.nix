# SPDX-License-Identifier: GPL-3.0-or-later
#
# The parity experiment (parity.sh): a VM that runs the same app under real
# Flatpak (the Flathub build) and under flatnix (the nixpkgs build, wrapped
# with this checkout's wrapPackage). A VM, so that nobody needs Flatpak on
# their own system and nothing of a real one is captured. `driver` runs
# outside Nix's build sandbox, because it downloads the Flathub apps.
#
#   nix build --impure -f tests/probe/parity.nix --argstr flake "path:$PWD" driver
{
  flake ? "path:${toString ../..}",
}:
let
  f = builtins.getFlake flake;
  system = builtins.currentSystem;
  pkgs = f.inputs.nixpkgs.legacyPackages.${system};
  inherit (pkgs) lib;
  wrap = package: f.lib.${system}.wrapPackage { inherit package; };
  # by the Flathub app ID that the wrapper resolves the package to
  apps = {
    # no home access, network, wayland/x11, dri
    "org.gnome.Calculator" = wrap pkgs.gnome-calculator;
    # xdg-run/gvfs, document portal for files
    "org.gnome.TextEditor" = wrap pkgs.gnome-text-editor;
    # network, filesystem=host
    "org.qbittorrent.qBittorrent" = wrap pkgs.qbittorrent;
    # network, filesystem=host, devices=all, many bus names
    "org.videolan.VLC" = wrap pkgs.vlc;
  };
  # The probe is static, and permissions come from an app's metadata and not
  # from its runtime. So one small runtime serves all apps.
  runtime = "org.freedesktop.Platform";
  branch = "24.08";

  capture = pkgs.writeShellApplication {
    name = "parity-capture";
    runtimeInputs = [
      pkgs.bubblewrap
      pkgs.dbus
      pkgs.flatpak
      pkgs.python3
    ];
    text = ''
      work=$(mktemp -d /var/tmp/flatnix-parity.XXXXXX)
      export FLATPAK_USER_DIR=$work/flatpak REFERENCE_DIR=/var/tmp/reference
      export PROBE=${f.packages.${system}.probe}/bin/probe WESTON=${pkgs.weston}/bin/weston
      export FLATNIX_RUN=${f.packages.${system}.flatnix-run-probe}/bin/flatnix-run
      # as on a system with Flatpak: both sides find its directories
      mkdir -p "$FLATPAK_USER_DIR" ~/.ssh ~/Documents ~/.local/share/flatpak/db ~/.var/app/org.example.App
      flatpak --user remote-add flathub https://dl.flathub.org/repo/flathub.flatpakrepo
      flatpak --user install -y --noninteractive --no-related flathub runtime/${runtime}/${pkgs.stdenv.hostPlatform.uname.processor}/${branch}
      flatpak --user install -y --noninteractive --no-deps --no-related flathub ${toString (lib.attrNames apps)}
      ${./.}/make-references.sh \
        ${toString (lib.mapAttrsToList (id: p: "--flatnix ${id}=${p}") apps)} \
        ${toString (map (id: "${id}@${runtime}//${branch}") (lib.attrNames apps))}
      flatpak --version
    '';
  };
in
pkgs.testers.runNixOSTest {
  name = "flatnix-parity";
  # not `machine`: scrub.py replaces the host name everywhere
  nodes.paritybox = {
    virtualisation = {
      memorySize = 3072;
      cores = 4;
      diskSize = 6144;
      # not the store of the system it runs on
      useNixStoreImage = true;
      qemu.options = [
        "-vga none"
        "-device virtio-gpu-pci"
      ];
    };
    hardware.graphics.enable = true;
    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
      linger = true;
      # a theme from the user's own profile (PARITY.md 4)
      packages = [ pkgs.adwaita-icon-theme ];
    };
  };
  testScript = ''
    paritybox.wait_for_unit("user@1000.service")
    paritybox.wait_until_succeeds("getent hosts dl.flathub.org", timeout=120)
    status, out = paritybox.execute(
        # in a scope: inside a service flatnix makes none of its own
        "systemd-run --user -M alice@ --wait --collect --quiet --pipe "
        "systemd-run --user --scope --quiet ${lib.getExe capture} 2>&1",
        timeout=1500,
    )
    print(out)
    assert status == 0, "the capture failed"
    paritybox.copy_from_machine("/var/tmp/reference")
  '';
}
