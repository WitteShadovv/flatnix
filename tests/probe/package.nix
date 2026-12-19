# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build with a static libc so the binary can be bind-mounted alone into any
# sandbox (Flatpak, bwrap, flatnix) without its runtime closure:
#
#   pkgs.pkgsStatic.callPackage ./tests/probe/package.nix { }
#
# Without a root flake:
#   nix build --impure --expr \
#     '(builtins.getFlake "nixpkgs").legacyPackages.${builtins.currentSystem}.pkgsStatic.callPackage ./tests/probe/package.nix { }'
{
  lib,
  stdenv,
}:

stdenv.mkDerivation {
  pname = "flatnix-probe";
  version = "1";

  src = lib.fileset.toSource {
    root = ./.;
    fileset = ./probe.c;
  };

  dontConfigure = true;

  buildPhase = ''
    runHook preBuild
    $CC -std=gnu11 -O2 -Wall -Wextra -Wno-unused-parameter -static -o probe probe.c
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    install -Dm755 probe $out/bin/probe
    runHook postInstall
  '';

  # A dynamically linked probe would silently fail inside a sandbox that only
  # has the binary bind-mounted; refuse to build one.
  doInstallCheck = true;
  installCheckPhase = ''
    if $READELF -l $out/bin/probe | grep -q 'Requesting program interpreter'; then
      echo "probe is not statically linked" >&2
      exit 1
    fi
    $out/bin/probe --host-ns
  '';

  meta = {
    description = "Sandbox introspection probe emitting a JSON report (flatnix tests)";
    homepage = "https://github.com/WitteShadovv/flatnix";
    license = lib.licenses.gpl3Plus;
    platforms = lib.platforms.linux;
    mainProgram = "probe";
  };
}
