# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-seccomp-gen: port of Flatpak's setup_seccomp() (see src/ header for
# the pinned upstream commit). Call with `pkgs.callPackage ./package.nix { }`.
{
  lib,
  stdenv,
  pkg-config,
  libseccomp,
}:

stdenv.mkDerivation {
  pname = "flatnix-seccomp-gen";
  # the project version (VERSION) and the pinned Flatpak commit
  version = "${lib.fileContents ../VERSION}-flatpak.7f83d9e";

  src = lib.fileset.toSource {
    root = ./.;
    fileset = ./src;
  };

  strictDeps = true;
  # $PKG_CONFIG is the (target-prefixed under cross) pkg-config wrapper.
  nativeBuildInputs = [ pkg-config ];
  buildInputs = [ libseccomp ];

  buildPhase = ''
    runHook preBuild
    $CC -O2 -Wall -Wextra -Wno-missing-field-initializers -Werror=implicit-function-declaration \
      -o flatnix-seccomp-gen src/flatnix-seccomp-gen.c \
      $(''${PKG_CONFIG:-pkg-config} --cflags --libs libseccomp)
    runHook postBuild
  '';

  installPhase = ''
    runHook preInstall
    install -Dm755 flatnix-seccomp-gen $out/bin/flatnix-seccomp-gen
    runHook postInstall
  '';

  meta = {
    description = "Generate seccomp BPF filters for bubblewrap, ported from Flatpak";
    homepage = "https://github.com/WitteShadovv/flatnix";
    license = lib.licenses.gpl3Plus;
    platforms = lib.platforms.linux;
    mainProgram = "flatnix-seccomp-gen";
  };
}
